//! 一块屏的冻结遮罩：冻结的画面由原生 NSImageView 垫在下面（见 `native::underlay_file`），
//! 这里画选区外的压暗、选区边框与控制点、尺寸标签、工具栏和操作提示，并把鼠标 / 按键交给选区状态机。

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::annotation::{BLOCK_SIZES, Tool, WIDTHS};
use super::geometry::{self, Handle, Hit, Rect};
use super::pointer::{self, Pointer};
use super::selector::{self, Effect, Selector, State};
use super::toolbar::{self, Edit};
use super::{Act, Mode, Primary, Session, Tab, act, is_close_key, native};
use crate::i18n::tr;
use crate::style::{self, Palette};

/// 选区外的压暗程度。
const DIM: f32 = 0.5;
/// 控制点边长（pt）。
const HANDLE: f32 = 8.;
/// 工具栏与选区的间距（pt）。
const TOOLBAR_GAP: f64 = 6.;

pub struct Overlay {
    session: Entity<Session>,
    index: usize,
    focus: FocusHandle,
    /// 鼠标的最新位置（本屏坐标），决定光标形状。
    mouse: geometry::Point,
    /// 鼠标在工具栏、提示条的控件上：指针归 GPUI（按钮手形、输入框 I 形），不按选区设。
    on_ui: bool,
    hex: Entity<InputState>,
    /// 文字工具的输入框，和正在输入的那段字的左上角（本屏坐标）；没在输入时是 None。
    text: Entity<InputState>,
    typing: Option<geometry::Point>,
    _observe: Subscription,
    _hex_input: Subscription,
    _text_input: Subscription,
}

impl Overlay {
    pub fn new(
        session: Entity<Session>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // 别的屏上的操作（在那里开始框选会清掉本屏的选区）也要让本屏重画。
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        let hex = cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB"));
        let hex_input = cx.subscribe_in(
            &hex,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = input.read(cx).value();
                    let hex = value.trim().trim_start_matches('#');
                    if hex.len() == 6
                        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                        && let Ok(color) = u32::from_str_radix(hex, 16)
                    {
                        this.edit(Edit::Color(color), cx);
                    }
                }
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                _ => {}
            },
        );
        let text = cx.new(|cx| InputState::new(window, cx));
        let text_input = cx.subscribe_in(
            &text,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                // 回车落字。输入法组字时的回车由输入法先收走（上屏拼音），不会到这里。
                InputEvent::PressEnter { .. } => this.commit_text(window, cx),
                // 框跟着字变宽。
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        Self {
            session,
            index,
            focus,
            mouse: geometry::Point::default(),
            on_ui: false,
            hex,
            text,
            typing: None,
            _observe: observe,
            _hex_input: hex_input,
            _text_input: text_input,
        }
    }

    /// 在 `at`（点下去的位置）开一个文字输入框：字的左上角让点下的位置落在第一行中间。
    fn start_text(&mut self, at: geometry::Point, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.session.read(cx).editor.text_size();
        let half = super::text::line_height(size) / 2.0;
        self.typing = Some(geometry::Point::new(at.x, at.y - half));
        let texting = (self.index, window.window_handle(), cx.entity().downgrade());
        self.session.update(cx, |session, _| session.texting = Some(texting));
        self.text.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// 把输入框里的字落到截图上（空的就当取消）。回车、点别处、换工具、复制 / 保存前都会调。
    fn commit_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.typing.take() else {
            return;
        };
        self.clear_texting(cx);
        let value = self.text.read(cx).value().to_string();
        self.text
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus.focus(window, cx);
        let index = self.index;
        self.session.update(cx, |session, cx| {
            if !session.selected().is_some_and(|(ix, _)| ix == index) {
                return;
            }
            let size = session.editor.text_size();
            let extent = super::text::measure(value.trim_end(), size);
            if session.editor.add_text(at, &value, size, extent) {
                crate::telemetry::capture_text_added(size);
            }
            // 只记字数，不记内容（自检核对输入法组字到底落下了什么）。
            super::log(cx, format!("text add {} chars", value.trim_end().chars().count()));
            cx.notify();
        });
        cx.notify();
    }

    /// Esc：丢掉正在输入的字，不关截图界面。
    fn cancel_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing.take().is_some() {
            self.clear_texting(cx);
            self.text
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn clear_texting(&self, cx: &mut Context<Self>) {
        let index = self.index;
        self.session.update(cx, |session, _| {
            if session.texting.as_ref().is_some_and(|(ix, ..)| *ix == index) {
                session.texting = None;
            }
        });
    }

    /// 别的屏正在输入文字时，这块屏上的点击算「点别处」：让那块屏落字，这一下不做别的
    /// （不清选区和标注，否则那块屏的草稿会留在已经没有选区的遮罩上）。返回是否这样处理了。
    fn commit_other_screen(&self, cx: &mut Context<Self>) -> bool {
        let Some((ix, handle, view)) = self.session.read(cx).texting.clone() else {
            return false;
        };
        if ix == self.index {
            return false;
        }
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |overlay, cx| overlay.commit_text(window, cx));
            });
        });
        true
    }

    /// 工具栏上的复制 / 保存 / 钉图等：先把正在输入的字落下，导出的图里才有它。
    fn press(&mut self, action: Act, window: &mut Window, cx: &mut Context<Self>) {
        if action != Act::Close {
            self.commit_text(window, cx);
        }
        cx.defer(move |cx| act(action, cx));
    }

    fn primary(&self, cx: &App) -> Act {
        let session = self.session.read(cx);
        match session.mode {
            Mode::Capture(_) if session.tab == Tab::Record => Act::Record,
            Mode::Capture(Primary::Copy) => Act::Copy,
            Mode::Capture(Primary::Save) => Act::Save,
            Mode::Ocr => Act::Recognize,
            Mode::Record => Act::Record,
        }
    }

    /// 选区状态机报告的结果 → 截图操作（推迟到本次事件处理之后：操作会关掉这个窗口）。
    fn apply(&self, effect: Effect, cx: &mut Context<Self>) {
        let action = match effect {
            Effect::Selected(_) if self.session.read(cx).mode == Mode::Ocr => Act::Recognize,
            Effect::Selected(_) if self.session.read(cx).mode == Mode::Record => Act::Record,
            Effect::Confirm => self.primary(cx),
            Effect::Close => Act::Close,
            Effect::None | Effect::Selected(_) => return,
        };
        cx.defer(move |cx| act(action, cx));
    }

    fn edit(&self, edit: Edit, cx: &mut Context<Self>) {
        // 声音开关在录屏模式的提示条上也有（那时还没有选区），改的是配置里记住的选择。
        match edit {
            Edit::SystemAudio | Edit::Microphone => {
                super::record::toggle_audio(edit == Edit::Microphone);
                self.session.update(cx, |_, cx| cx.notify());
                return;
            }
            _ => {}
        }
        self.session.update(cx, |session, cx| {
            if session.busy
                || matches!(session.mode, Mode::Ocr | Mode::Record)
                || !session.selected().is_some_and(|(ix, _)| ix == self.index)
            {
                return;
            }
            if let Edit::Tab(tab) = edit {
                if tab != session.tab && !session.editor.drawing() {
                    session.tab = tab;
                    // 录屏没有标注：切过去时收起标注工具，已画的标注留着（切回截图还在）。
                    session.editor.tool = None;
                }
                cx.notify();
                return;
            }
            if session.tab == Tab::Record {
                return;
            }
            match edit {
                Edit::Select(tool) => session.select_tool(self.index, tool, cx),
                Edit::Undo => session.editor.undo(),
                Edit::Redo => session.editor.redo(),
                Edit::Color(color) => session.editor.color = Some(color),
                Edit::Width(width) => session.editor.width = width,
                Edit::BlockSize(size) => session.editor.block_size = size,
                Edit::StepSize(step) => match session.editor.tool {
                    Some(Tool::Mosaic) => {
                        let size = &mut session.editor.block_size;
                        *size = size.saturating_add_signed(step).min(BLOCK_SIZES.len() - 1);
                    }
                    Some(_) => {
                        let width = &mut session.editor.width;
                        *width = width.saturating_add_signed(step).min(WIDTHS.len() - 1);
                    }
                    None => {}
                },
                Edit::Tab(_) | Edit::SystemAudio | Edit::Microphone => {}
            }
            cx.notify();
        });
    }

    fn toolbar_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        match edit {
            // 改颜色、字号时接着输入，正在输入的字跟着变。
            Edit::Color(_) | Edit::Width(_) | Edit::StepSize(_) if self.typing.is_some() => {
                self.edit(edit, cx);
                self.text.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
                return;
            }
            // 撤销时正在输入的字直接丢掉（还没落下，撤销的就是它）。
            Edit::Undo if self.typing.is_some() => {
                self.cancel_text(window, cx);
                return;
            }
            _ => self.commit_text(window, cx),
        }
        self.focus.focus(window, cx);
        self.edit(edit, cx);
        if matches!(edit, Edit::Select(_) | Edit::Color(_)) {
            let color = self.session.read(cx).editor.color();
            let value = format!("#{color:06X}");
            self.hex
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// 鼠标下此刻该用的指针（规则见 `pointer::pick`）。
    fn pointer(&self, cx: &App) -> Pointer {
        let session = self.session.read(cx);
        let editor = &session.editor;
        let on_text = editor.tool == Some(Tool::Text) && editor.text_at(self.mouse).is_some();
        pointer::pick(
            &session.selectors[self.index].state,
            self.mouse,
            editor.tool,
            on_text,
            editor.drawing(),
        )
    }

    /// 把指针设成鼠标下该有的样子。只在本窗口收到的鼠标事件里调：鼠标就在这块遮罩上，
    /// 而 `[NSCursor set]` 是全局的，别的屏的遮罩不能跟着改。屏幕外的图形自检不碰用户的指针。
    fn show_pointer(&self, window: &mut Window, cx: &App) {
        if super::offscreen() {
            return;
        }
        if self.on_ui {
            native::release_pointer(window);
        } else {
            native::set_pointer(window, self.pointer(cx));
        }
    }

    fn on_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = local(event.position);
        self.mouse = p;
        // 正在输入时点别处：落字，这一下不做别的。
        if self.typing.is_some() {
            self.commit_text(window, cx);
            return;
        }
        if self.commit_other_screen(cx) {
            return;
        }
        self.focus.focus(window, cx);
        let index = self.index;
        let mut type_at = None;
        let effect = self.session.update(cx, |session, cx| {
            if session.busy {
                return Effect::None;
            }
            if let Some((screen, selection)) = session.selected() {
                if screen == index
                    && let Some(tool) = session.editor.tool
                {
                    if selection.contains(p) {
                        if tool == Tool::Text {
                            // 点在已有的字上：拖动它；点在空白处：开输入框。
                            match session.editor.text_at(p) {
                                Some(mark) => session.editor.begin_move(mark, p),
                                None => type_at = Some(p),
                            }
                        } else {
                            session.editor.begin(tool, p);
                        }
                        cx.notify();
                    }
                    return Effect::None;
                }
                if screen != index || session.selectors[index].hit(p) == Hit::Outside {
                    session.editor.clear();
                }
            }
            // 选区只在一块屏上。
            for (ix, selector) in session.selectors.iter_mut().enumerate() {
                if ix != index {
                    *selector = Selector::new(selector.bounds);
                }
            }
            let effect = session.selectors[index].press(
                p,
                event.click_count,
                &session.screens[index].screen.windows,
            );
            cx.notify();
            effect
        });
        if let Some(at) = type_at {
            // 根元素按下时会把焦点抢回遮罩（track_focus）：这一下的焦点归输入框。
            window.prevent_default();
            self.start_text(at, window, cx);
        }
        self.show_pointer(window, cx);
        self.apply(effect, cx);
    }

    fn on_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = local(event.position);
        self.mouse = p;
        self.on_ui = super::toolbar::take_hovered();
        let index = self.index;
        let effect = self.session.update(cx, |session, cx| {
            if session.busy {
                return Effect::None;
            }
            let effect = if session.editor.drawing() {
                if event.pressed_button != Some(MouseButton::Left) {
                    // 跨屏松开时，结束留在原屏上的笔迹。
                    session.editor.finish();
                } else if let Some((ix, rect)) = session.selected()
                    && ix == index
                {
                    session.editor.drag(p, event.modifiers.shift, rect);
                }
                Effect::None
            } else if event.pressed_button == Some(MouseButton::Left) {
                session.selectors[index].drag(p);
                Effect::None
            } else if let Some(pressing) = session.selectors.iter_mut().find(|s| s.pressing()) {
                // 在另一块屏上松开了鼠标，按下的那块屏没收到松开：补上。
                pressing.finish()
            } else {
                if session.editor.tool.is_some()
                    && matches!(session.selectors[index].state, State::Selected { .. })
                {
                    return Effect::None;
                }
                let windows = &session.screens[index].screen.windows;
                selector::hover_on(&mut session.selectors, index, p, windows);
                Effect::None
            };
            cx.notify();
            effect
        });
        self.show_pointer(window, cx);
        self.apply(effect, cx);
    }

    fn on_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = local(event.position);
        let index = self.index;
        let effect = self.session.update(cx, |session, cx| {
            if session.busy {
                return Effect::None;
            }
            let effect = if session.editor.drawing() {
                if let Some((ix, rect)) = session.selected()
                    && ix == index
                {
                    session.editor.drag(p, event.modifiers.shift, rect);
                }
                session.editor.finish();
                Effect::None
            } else {
                session.selectors[index].release(p)
            };
            cx.notify();
            effect
        });
        // 松手后选区刚定下来：鼠标停在角上就该马上是对角箭头，不必再动一下。
        self.show_pointer(window, cx);
        self.apply(effect, cx);
    }

    fn on_right(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 右键先丢掉正在输入的字（和其他工具右键取消正在画的一笔一样）。
        if self.typing.is_some() {
            self.cancel_text(window, cx);
            return;
        }
        let effect = self.session.update(cx, |session, cx| {
            if session.busy {
                return Effect::None;
            }
            if session.editor.cancel() || session.editor.tool.take().is_some() {
                cx.notify();
                return Effect::None;
            }
            session.editor.clear();
            // 哪块屏上有选区就取消哪块的；都没有时右键关闭截图。
            let effect = match session
                .selectors
                .iter_mut()
                .find(|s| !matches!(s.state, State::Idle { .. }))
            {
                Some(selector) => selector.right_click(),
                None => Effect::Close,
            };
            cx.notify();
            effect
        });
        self.apply(effect, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 在 HEX 颜色框里打字时按键归输入框，但 Esc / ⌘W 照样关掉截图界面，⌘S 照样保存
        // （正在输入的文字先落下，见下）。
        let save = event.keystroke.key == "s" && event.keystroke.modifiers.platform;
        if self.hex.focus_handle(cx).is_focused(window)
            && !is_close_key(&event.keystroke)
            && !save
        {
            return;
        }
        // 正在输入文字：按键归输入框；Esc 只丢掉这段字，⌘W 照样关掉截图界面，
        // ⌘S 先落字再保存（输入框不管 ⌘S，导出的图里要有这段字）。
        if self.typing.is_some() {
            let keystroke = &event.keystroke;
            if keystroke.key == "escape" {
                cx.stop_propagation();
                self.cancel_text(window, cx);
                return;
            }
            if keystroke.key == "s" && keystroke.modifiers.platform {
                self.commit_text(window, cx);
            } else if !is_close_key(keystroke) {
                return;
            }
        }
        let keystroke = &event.keystroke;
        let command = keystroke.modifiers.platform;
        // 录屏没有标注、复制、保存：只认回车（开始录制）和关闭键。
        let recording = {
            let session = self.session.read(cx);
            session.mode == Mode::Record || session.tab == Tab::Record
        };
        if recording {
            let action = match keystroke.key.as_str() {
                _ if is_close_key(keystroke) => Act::Close,
                "enter" => Act::Record,
                _ => return,
            };
            cx.stop_propagation();
            cx.defer(move |cx| act(action, cx));
            return;
        }
        let edit = match keystroke.key.as_str() {
            "z" if command && keystroke.modifiers.shift => Some(Edit::Redo),
            "z" if command => Some(Edit::Undo),
            key if !keystroke.modifiers.modified() => toolbar::key_tool(key),
            _ => None,
        };
        if let Some(edit) = edit {
            cx.stop_propagation();
            self.toolbar_edit(edit, window, cx);
            return;
        }
        let action = match keystroke.key.as_str() {
            _ if is_close_key(keystroke) => Act::Close,
            "enter" => self.primary(cx),
            "c" if command => Act::Copy,
            "s" if command => Act::Save,
            _ => return,
        };
        cx.stop_propagation();
        cx.defer(move |cx| act(action, cx));
    }
}

impl Overlay {
    /// 正在输入的文字框：字的颜色、字号、字体和落下后一样（所见即所得），外面一圈细框标出正在编辑。
    fn text_box(
        &self,
        at: geometry::Point,
        editor: &super::annotation::Editor,
        pal: &Palette,
        cx: &App,
    ) -> impl IntoElement {
        let size = editor.text_size();
        let line = super::text::line_height(size);
        let value = self.text.read(cx).value();
        // 宽度按已输入的字量出来，再留一个字宽给光标和正在组字的拼音。
        let width = super::text::measure(&value, size).0 + size * 1.5;
        let inset = 3.0;
        div()
            .absolute()
            .left(px((at.x - inset) as f32))
            .top(px((at.y - inset) as f32))
            .p(px((inset - 1.0) as f32))
            .border_1()
            .border_color(pal.accent)
            .rounded(px(3.))
            // 点在框里是在编辑，不是「点别处落字」。
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child({
                let input = super::preview::text_style(
                    Input::new(&self.text)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false),
                    editor.color(),
                    size,
                )
                .px_0()
                .py_0()
                .w(px(width as f32));
                // `Input::h` 只管多行输入框；单行的高度走 Styled，正好一行，字和落下后的位置一致。
                Styled::h(input, px(line as f32))
            })
    }
}

fn local(position: Point<Pixels>) -> geometry::Point {
    geometry::Point::new(f64::from(position.x), f64::from(position.y))
}

fn at(rect: Rect) -> Div {
    div()
        .absolute()
        .left(px(rect.x as f32))
        .top(px(rect.y as f32))
        .w(px(rect.w as f32))
        .h(px(rect.h as f32))
}

/// GPUI 那层的指针：工具栏按钮间的空隙沿用它，原生指针没接管时（屏幕外的图形自检）也是它。
/// GPUI 没有四向移动指针，用张开的手代替。
fn gpui_cursor(pointer: Pointer) -> CursorStyle {
    match pointer {
        Pointer::Crosshair => CursorStyle::Crosshair,
        Pointer::Move | Pointer::OpenHand => CursorStyle::OpenHand,
        Pointer::ResizeUpDown => CursorStyle::ResizeUpDown,
        Pointer::ResizeLeftRight => CursorStyle::ResizeLeftRight,
        Pointer::ResizeNorthWestSouthEast => CursorStyle::ResizeUpLeftDownRight,
        Pointer::ResizeNorthEastSouthWest => CursorStyle::ResizeUpRightDownLeft,
        Pointer::IBeam => CursorStyle::IBeam,
        Pointer::ClosedHand => CursorStyle::ClosedHand,
    }
}

/// 选区外的压暗：没有选区时整屏压暗，有选区（或悬停的窗口）时在它周围拼四块。
fn dimming(hole: Option<Rect>, bounds: Rect) -> Vec<Div> {
    let shade = |rect: Rect| at(rect).bg(black().opacity(DIM));
    let Some(hole) = hole else {
        return vec![shade(bounds)];
    };
    vec![
        shade(Rect::new(0.0, 0.0, bounds.w, hole.y)),
        shade(Rect::new(
            0.0,
            hole.bottom(),
            bounds.w,
            bounds.h - hole.bottom(),
        )),
        shade(Rect::new(0.0, hole.y, hole.x, hole.h)),
        shade(Rect::new(
            hole.right(),
            hole.y,
            bounds.w - hole.right(),
            hole.h,
        )),
    ]
}

/// 选区左上角上方的尺寸标签（像素，和存出来的图片一致）；上面放不下就放进选区里。
fn size_label(sel: Rect, scale: f64, pixels: (u32, u32)) -> Option<Div> {
    let crop = geometry::pixel_crop(sel, scale, pixels)?;
    let top = if sel.y >= 26.0 {
        sel.y - 24.0
    } else {
        sel.y + 4.0
    };
    Some(
        div()
            .absolute()
            .left(px((sel.x + if sel.y >= 26.0 { 0.0 } else { 4.0 }) as f32))
            .top(px(top as f32))
            .px(px(6.))
            .h(px(20.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .bg(black().opacity(crate::style::SCRIM_HINT))
            .text_color(white())
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .child(format!("{} × {} px", crop.w, crop.h)),
    )
}

fn handles(sel: Rect, pal: &Palette) -> Vec<Div> {
    Handle::ALL
        .iter()
        .map(|handle| {
            let c = handle.center(sel);
            let half = f64::from(HANDLE) / 2.0;
            at(Rect::new(
                c.x - half,
                c.y - half,
                f64::from(HANDLE),
                f64::from(HANDLE),
            ))
            .rounded(px(2.))
            .bg(white())
            .border_1()
            .border_color(pal.accent)
        })
        .collect()
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = style::palette(window);
        let session = self.session.read(cx);
        let frozen = &session.screens[self.index];
        let selector = &session.selectors[self.index];
        let bounds = frozen.bounds();
        let selection = selector.selection();
        let hover = selector.hover();
        let selected = matches!(selector.state, State::Selected { .. });
        let pressing = selector.pressing();
        let hole = selection.or(hover);
        let annotating = selected && session.editor.tool.is_some();
        let cursor = gpui_cursor(self.pointer(cx));
        let ocr = session.mode == Mode::Ocr;
        // 「区域录屏」快捷键：松手就开录，不出工具栏。
        let direct = ocr || session.mode == Mode::Record;
        let busy = session.busy;
        let tab = session.tab;
        let primary = self.primary(cx);

        let mut root = div()
            .id("capture-overlay")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .cursor(cursor)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            // 拖出窗口（到另一块屏）后松开：事件仍送给按下的这个窗口，但落在根元素外面。
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_up))
            .children(dimming(hole, bounds));

        if let Some(sel) = selection.filter(|_| selected && !ocr) {
            let marks = session.editor.preview();
            if !marks.is_empty() {
                root = root.child(super::preview::layer(
                    sel,
                    marks,
                    session.mosaic(self.index).cloned(),
                ));
            }
            if let Some(at) = self.typing {
                root = root.child(self.text_box(at, &session.editor, &pal, cx));
            }
        }
        if let Some(rect) = hole {
            // 悬停的窗口用粗一点的框提示「单击选中它」；选区用细框加控制点。
            let border = at(rect).border_color(pal.accent);
            root = root.child(if selection.is_some() {
                border.border_1()
            } else {
                border.border_2()
            });
        }
        if let Some(sel) = selection {
            root = root.children(size_label(sel, frozen.scale, frozen.pixels));
            if selected && !pressing && !ocr && !annotating {
                root = root.children(handles(sel, &pal));
            }
            if selected && !pressing && !direct && !busy {
                let top_inset = frozen.screen.safe_area_top.max(frozen.visible().y);
                let toolbar_bounds = geometry::toolbar_bounds(bounds, top_inset);
                let origin =
                    geometry::toolbar_origin(sel, toolbar::size(tab), toolbar_bounds, TOOLBAR_GAP);
                let entity = cx.entity();
                root = root.child(
                    div()
                        .absolute()
                        .left(px(origin.x as f32))
                        .top(px(origin.y as f32))
                        .child(toolbar::editor_toolbar(
                            &session.editor,
                            tab,
                            super::record::audio(),
                            primary,
                            &self.hex,
                            toolbar::options_offset(origin.y, toolbar_bounds),
                            &pal,
                            Rc::new(move |edit, window, cx| {
                                entity.update(cx, |overlay, cx| {
                                    overlay.toolbar_edit(edit, window, cx)
                                })
                            }),
                            {
                                let entity = cx.entity();
                                Rc::new(move |action, window, cx| {
                                    entity.update(cx, |overlay, cx| overlay.press(action, window, cx))
                                })
                            },
                        )),
                );
            }
        } else if !pressing {
            let hint = if ocr {
                tr(
                    "框选要识别的文字 · 单击选中窗口 · Esc 退出",
                    "Select the text to recognize · Click a window to pick it · Esc to quit",
                )
            } else if session.mode == Mode::Record {
                tr(
                    "框选要录制的区域 · 单击选中窗口 · Esc 退出",
                    "Select the area to record · Click a window to pick it · Esc to quit",
                )
            } else {
                tr(
                    "拖动框选 · 单击选中窗口 · Esc 退出",
                    "Drag to select · Click a window to pick it · Esc to quit",
                )
            };
            root = root.child(
                div()
                    .absolute()
                    .top(px(48.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(14.))
                            .py(px(7.))
                            .rounded(px(16.))
                            .bg(black().opacity(crate::style::SCRIM_HINT))
                            .text_color(white())
                            .text_size(px(13.))
                            .child(hint)
                            // 快捷键直接开录时没有工具栏：声音开关放在这条提示上，开录前就能改。
                            .when(session.mode == Mode::Record, |bar| {
                                let entity = cx.entity();
                                bar.children(toolbar::hint_audio_toggles(
                                    super::record::audio(),
                                    Rc::new(move |edit, _, cx| {
                                        entity.update(cx, |overlay, cx| overlay.edit(edit, cx))
                                    }),
                                ))
                            }),
                    ),
            );
        }
        root
    }
}
