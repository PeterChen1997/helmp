//! 切换条浮层：屏幕（指针所在那块）正中一块圆角面板，一格一个 App：图标、编号、名字，运行中的 App
//! 名字下有个小圆点。不抢焦点（前台 App 不变，松开修饰键前键盘照常属于它），可以点。
//!
//! 第一行是 1…9、0，后面每行十个字母键，和键盘上数字行的排布一致，看一眼就知道按哪个。

use std::rc::Rc;

use gpui_kit::*;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen};

use crate::capture::geometry::Rect;
use crate::capture::native;
use crate::providers::plugins::switcher::{AppEntry, KEYS};

/// 每行几格（和数字行一样十个）。
pub const COLUMNS: usize = 10;
const TILE_W: f64 = 84.0;
const TILE_H: f64 = 96.0;
const PAD: f64 = 14.0;
const NOTE_H: f64 = 26.0;
const ICON: f32 = 48.0;
const EMPTY_W: f64 = 360.0;

/// 浮层的大小（pt）。`note`：底部有一行提示（找不到的固定 App、没有可切换的 App）。
pub fn bar_size(count: usize, note: bool) -> (f64, f64) {
    let note_h = if note { NOTE_H } else { 0.0 };
    if count == 0 {
        return (EMPTY_W, PAD * 2.0 + NOTE_H);
    }
    let columns = count.min(COLUMNS) as f64;
    let rows = count.div_ceil(COLUMNS) as f64;
    let w = (columns * TILE_W + PAD * 2.0).max(if note { EMPTY_W } else { 0.0 });
    (w, rows * TILE_H + PAD * 2.0 + note_h)
}

pub struct Bar {
    apps: Vec<AppEntry>,
    note: Option<SharedString>,
    on_pick: Rc<dyn Fn(usize)>,
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pal = crate::style::palette(window);
        let tiles = self.apps.iter().enumerate().map(|(ix, app)| {
            let pick = self.on_pick.clone();
            let key = KEYS.get(ix).copied().unwrap_or(' ');
            let icon = crate::provider::Icon::File(app.path.clone().into());
            div()
                .id(ix)
                .w(px(TILE_W as f32))
                .h(px(TILE_H as f32))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .rounded(px(10.))
                .hover(|style| style.bg(pal.key_bg))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    pick(ix);
                })
                .child(crate::launcher::icon_element(&icon, px(ICON), &pal))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .min_w(px(18.))
                                .h(px(18.))
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(pal.accent)
                                .text_color(pal.accent_fg)
                                .text_size(px(11.))
                                .font_weight(FontWeight::BOLD)
                                .child(key.to_string()),
                        )
                        .child(
                            div()
                                .size(px(5.))
                                .rounded_full()
                                .bg(if app.running {
                                    pal.muted
                                } else {
                                    transparent_black()
                                }),
                        ),
                )
                .child(
                    div()
                        .w(px((TILE_W - 8.0) as f32))
                        .text_center()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(pal.fg)
                        .child(app.name.clone()),
                )
        });
        let rows: Vec<Vec<_>> = {
            let mut rows: Vec<Vec<_>> = Vec::new();
            for (ix, tile) in tiles.enumerate() {
                if ix % COLUMNS == 0 {
                    rows.push(Vec::new());
                }
                if let Some(row) = rows.last_mut() {
                    row.push(tile);
                }
            }
            rows
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(PAD as f32))
            .rounded(px(16.))
            .bg(pal.window)
            .border_1()
            .border_color(pal.separator)
            .children(rows.into_iter().map(|row| div().flex().children(row)))
            .children(self.note.clone().map(|note| {
                div()
                    .h(px(NOTE_H as f32))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(pal.muted)
                    .child(note)
            }))
    }
}

/// 指针所在屏的可见区域（AppKit 全局坐标）。
fn visible_frame_under_pointer() -> Option<Rect> {
    let mtm = MainThreadMarker::new()?;
    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let screen = screens
        .iter()
        .find(|screen| {
            let f = screen.frame();
            mouse.x >= f.origin.x
                && mouse.x < f.origin.x + f.size.width
                && mouse.y >= f.origin.y
                && mouse.y < f.origin.y + f.size.height
        })
        .or_else(|| NSScreen::mainScreen(mtm))?;
    let v = screen.visibleFrame();
    Some(Rect::new(v.origin.x, v.origin.y, v.size.width, v.size.height))
}

/// 在指针所在屏的正中打开浮层。
pub fn open(
    apps: Vec<AppEntry>,
    note: Option<String>,
    on_pick: Rc<dyn Fn(usize)>,
    cx: &mut App,
) -> anyhow::Result<AnyWindowHandle> {
    let (w, h) = bar_size(apps.len(), note.is_some());
    let screen = visible_frame_under_pointer()
        .ok_or_else(|| anyhow::anyhow!("no screen for the app switcher"))?;
    let frame = Rect::new(
        screen.x + (screen.w - w) / 2.0,
        screen.y + (screen.h - h) / 2.0,
        w,
        h,
    );
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(w as f32), px(h as f32)),
        ))),
        ..Default::default()
    };
    let note = note.map(SharedString::from);
    let handle = crate::settings::open_transparent_window(options, cx, |_, cx| {
        cx.new(|_| Bar {
            apps,
            note,
            on_pick,
        })
    })?;
    handle.update(cx, |_, window, _| {
        // 和钉图一样：能点、不激活 Helmp、Helmp 隐藏时也留着。
        native::setup(window, native::Kind::Pin, frame, false);
        native::present(window, false, false);
    })?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn size_grows_by_rows_of_ten() {
        // 一行最多十格（对应数字行 1…0），第 11 个起换行；空列表也有地方写「没有可切换的 App」。
        assert_eq!(bar_size(3, false), (3.0 * TILE_W + PAD * 2.0, TILE_H + PAD * 2.0));
        assert_eq!(bar_size(10, false).0, bar_size(25, false).0);
        assert_eq!(bar_size(11, false).1, 2.0 * TILE_H + PAD * 2.0);
        assert_eq!(bar_size(36, false).1, 4.0 * TILE_H + PAD * 2.0);
        assert_eq!(bar_size(0, true), (EMPTY_W, PAD * 2.0 + NOTE_H));
        // 有提示时宽度至少能放下一句话。
        assert!(bar_size(1, true).0 >= EMPTY_W);
    }
}
