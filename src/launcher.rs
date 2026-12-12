//! 启动器面板：统一的 Spotlight 式结构（设计稿「统一的面板结构」）。
//!
//! 720 × 520：顶部 60 搜索栏，底部 40 状态栏，中间三种视图之一——
//! 列表 / 列表 + 详情 / 表单 + 详情。插件只给数据（`provider.rs`），这里负责全部渲染与按键。
//!
//! 根搜索固定宽 600：空输入时只有 52 高的搜索栏；打字后按结果向下长高，520 封顶。
//! 进入范围（Tab）或展示执行结果时展开到 720 × 520，水平中心和顶边保持原位。
//!
//! 按键：↑↓ 选择，↵ 主操作，⌘K 操作菜单，次级操作自带快捷键，⇥ 进入选中项的扩展 / 切换范围内的筛选，
//! 范围内 ↑ 调出历史输入（如翻译过的原文），esc 依次关闭操作菜单 → 清掉结果 → 退出范围 → 隐藏面板。
//!
//! 表单项标了 `auto_run` 时（翻译），输入停顿 `AUTO_RUN_DELAY` 后自动执行，等待和执行期间详情区显示加载占位。

use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::Popover;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{
    Input, InputEvent, InputState, Position, Textarea, TextareaState,
};
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListItem, ListState};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable as _, Icon, IconName, IndexPath, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::engine::{Engine, RECENT_ID_PREFIX};
use crate::i18n::{tr, trf};
use crate::provider::{
    Accessory, Action, ActionInput, Block, Detail, FieldKind, Form, Icon as ItemIcon, Item,
    NamedAction, Outcome, Scope,
};
use crate::providers::agents;
use crate::providers::clipboard::macos as clipboard_macos;
use crate::style::{self, Palette};

/// 面板创建时的尺寸：根搜索空输入时只有一行搜索栏（最高长到 `PANEL_MAX_HEIGHT`）。
pub const COMPACT_SIZE: Size<Pixels> = size(px(COMPACT_WIDTH), px(SEARCH_BAR_HEIGHT));
const COMPACT_WIDTH: f32 = 600.;
const PANEL_WIDTH: f32 = 720.;
const PANEL_MAX_HEIGHT: f32 = 520.;
/// 根搜索的尺寸（设计稿方向 A「尺寸与行为说明」，单位 pt）。高度按这些数算出来，渲染也用同一组数，
/// 两边不一致时列表会被截掉一截或下面空一截。
const SEARCH_BAR_HEIGHT: f32 = 52.;
const COMPACT_ROW_HEIGHT: f32 = 40.;
const COMPACT_SECTION_HEIGHT: f32 = 24.;
const COMPACT_LIST_TOP: f32 = 4.;
const COMPACT_LIST_BOTTOM: f32 = 8.;
const NO_RESULTS_HEIGHT: f32 = 44.;
/// 列表超出 520 后，底部渐隐的高度。
const COMPACT_FADE: f32 = 36.;
/// ⌘K 菜单在根搜索里离面板下沿的距离（没有底栏）。
const COMPACT_MENU_BOTTOM: f32 = 10.;
/// 结果行、选中底板的圆角：面板圆角 26、列表离面板边 8，行用 14 才不显得比外角「方」
/// （严格同心是 18，但 40 高的行会变成胶囊）。⌘K 菜单 16、菜单里的行 10。
const ROW_RADIUS: f32 = 14.;
const MENU_RADIUS: f32 = 16.;
const MENU_ROW_RADIUS: f32 = 10.;
/// 进出范围后内容淡入前等的那一小段，占整段（`motion::BASE`）的比例：180 ms 里先等 40 ms。
const CONTENT_FADE_DELAY: f32 = 0.22;
/// 范围标签展开动画的宽度上限（标签本身按文字定宽，远小于它）。
const SCOPE_LABEL_MAX: f32 = 240.;
/// 结果列表左右的内边距：选中底板按它对齐。
const LIST_PAD_X: f32 = 8.;
/// 范围里（非精简形态）列表上下的内边距。
const LIST_PAD_Y: f32 = 4.;
const SIDE_WIDTH: Pixels = px(310.);
const FORM_SIDE_PADDING: Pixels = px(20.);

/// 面板可见时定期重查，让 agent 状态、剪贴板等后台变化与新生成的图标反映到界面。
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// 输入即译：输入停顿这么久才自动执行，避免每敲一个字就调一次模型。
const AUTO_RUN_DELAY: Duration = Duration::from_millis(400);

/// 隐藏超过这么久再唤起，就清空上次输入回到空白搜索（参考 Raycast「Pop to Root Search」默认 90 秒）。
/// `HELMP_RESET_AFTER_SECS` 优先于设置里的值，0 表示每次唤起都清空。
fn reset_after() -> Duration {
    std::env::var("HELMP_RESET_AFTER_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(crate::config::get().general.reset_after_secs))
}

/// 面板为了展示结果重新弹出后（动作执行时面板是收起的），这么久之内失去焦点不收起，而是把焦点要回来。
///
/// 动作在面板收起后执行，期间焦点可能在别的进程手里（以前的 `screencapture -i`、权限弹窗、被激活的其他 App）。
/// 那个进程结束时系统会把前台还给原来的 App，这一下常常晚于面板重新弹出——要是照常 150 ms 后收起，
/// 结果（出错说明、「前往授权」）就一闪而过，用户以为什么都没发生。过了这段时间再失去焦点，才是用户自己点走了。
const RESHOW_GRACE: Duration = Duration::from_millis(1200);

/// 面板失去焦点 150 ms 后仍不在前台时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deactivated {
    /// 已经隐藏或焦点又回来了：什么也不做。
    Ignore,
    /// 用户点到了别处：收起面板。
    Hide,
    /// 刚为展示结果弹出，焦点是被别的进程抢走的：重新激活面板。
    Reclaim,
}

/// `reshown_for`：距离面板为展示结果重新弹出过了多久（不是为结果弹出的为 None）。
fn on_deactivated(visible: bool, active: bool, reshown_for: Option<Duration>) -> Deactivated {
    if !visible || active {
        return Deactivated::Ignore;
    }
    match reshown_for {
        Some(elapsed) if elapsed < RESHOW_GRACE => Deactivated::Reclaim,
        _ => Deactivated::Hide,
    }
}

/// 唤起时是否清空上次输入。
/// - 刚执行过一个结果（`executed`）：任务已完成，下次唤起是新任务，清空。
/// - 隐藏时长达到阈值：大概率是新的意图，清空。
/// - 否则保留上次输入（调用方会全选它，直接打字即替换），方便改一下再搜。
fn should_reset(hidden_for: Option<Duration>, reset_after: Duration, executed: bool) -> bool {
    executed || hidden_for.is_some_and(|hidden_for| hidden_for >= reset_after)
}

/// 剪贴板历史的范围 id（Esc 在这里直接收起面板，见 [`on_escape`]）。
const CLIPBOARD_SCOPE: &str = "clipboard";
const TRANSLATE_SCOPE: &str = "translate";

/// 面板里按 Esc（⌘K 菜单没开时）做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    /// 关掉正在展示的结果，回到列表。
    DismissResult,
    /// 退出范围，回到主搜索。
    ExitScope,
    /// 关掉 Tab 调出的扩展列表，回到原来的输入。
    CloseExtensions,
    /// 收起面板。
    Hide,
}

/// - 有结果在展示：先关掉结果（它盖在列表上，关掉后还在原来的范围里）。
/// - 在剪贴板范围里：直接收起面板，不退回主搜索。剪贴板是「唤起 → 挑一条 → 走」的工具，
///   用户明确要求 Esc 直接关闭；输入了筛选词也一样直接收起，不先清空输入。
/// - 其他范围：退回主搜索（插件命令的表单靠它「返回」）。
/// - 主搜索里按 Tab 调出了扩展列表（`browsing`）：先关掉列表，回到原来的输入，再按才收起。
/// - 主搜索：收起面板。
fn on_escape(showing_result: bool, scope: Option<&str>, browsing: bool) -> Escape {
    match scope {
        _ if showing_result => Escape::DismissResult,
        Some(CLIPBOARD_SCOPE) => Escape::Hide,
        Some(_) => Escape::ExitScope,
        None if browsing => Escape::CloseExtensions,
        None => Escape::Hide,
    }
}

/// 这批结果是不是一张「新列表」：进入范围、切换筛选（`flagged`），或者输入变了。
///
/// 输入变了以后，上一批的第一条往往还在新结果里、只是不再排第一（打 `pr` 时第一条是 Processes，
/// 再打一个 `e` 第一条成了「预览」）。按 id 留在原来那条上的话，回车执行的就不是眼前的第一条。
/// 所以只有同一个输入的后台刷新才保持选中项。
fn is_new_list(flagged: bool, shown_query: &str, query: &str) -> bool {
    flagged || shown_query != query
}

/// 同一个输入的后台刷新：已经显示出来的小节保持原来的先后，新出现的小节排到最后。
///
/// 文件搜索要等 Spotlight（首次查询 1–3 秒），结果晚到时引擎按分数把「文件」排到中间，
/// 下面的行整体下移——用户已经在看、甚至已经按过 ↓ 了。晚到的排在末尾，眼前的行就不动。
/// 小节内部仍按引擎给的顺序。
fn keep_section_order(shown: &[Item], mut fresh: Vec<Item>) -> Vec<Item> {
    let mut order: Vec<String> = Vec::new();
    for badge in shown.iter().chain(&fresh).map(|item| &item.badge) {
        if !order.contains(badge) {
            order.push(badge.clone());
        }
    }
    // 稳定排序：只调整小节之间的先后。
    fresh.sort_by_key(|item| order.iter().position(|badge| badge == &item.badge));
    fresh
}

/// 表单里原地执行的请求编号：结果回来时不是当前这一次就作废。
///
/// 输入即译时旧请求可能晚到。不光是「又发了一次新请求」要作废旧的——原文一改（防抖还没到点、
/// 新请求还没发）旧请求就已经对不上了，这时候回来的译文不能显示在新原文旁边。
#[derive(Default)]
struct FormRuns(u64);

impl FormRuns {
    /// 开始一次新的执行，返回它的编号。
    fn start(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }

    /// 表单内容变了：在途的请求全部作废。
    fn supersede(&mut self) {
        self.0 += 1;
    }

    fn is_current(&self, run: u64) -> bool {
        self.0 == run
    }
}

/// 面板改尺寸时怎么过渡。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resize {
    /// 一帧到位：唤起、收起。面板出现的那一下必须是最终尺寸，不能先出来再变形。
    Jump,
    /// 根搜索里结果多了少了：只变高度。
    Height,
    /// 进出范围：宽高一起变，顶边和水平中心不动。
    Morph,
}

/// `settled`：面板这次唤起后已经画过一帧（见 `Launcher::settled`）。带着范围唤起、为展示结果重新弹出时
/// 还没画过，直接到位。
fn resize_transition(visible: bool, settled: bool, was_compact: bool, compact: bool) -> Resize {
    match (visible, was_compact == compact) {
        (false, _) => Resize::Jump,
        (true, true) if compact => Resize::Height,
        (true, false) if settled => Resize::Morph,
        (true, _) => Resize::Jump,
    }
}

/// 根搜索选中行右侧的提示要不要带上动作名。短的（打开、粘贴、Open）带上，告诉用户回车做什么；
/// 长的（「在浏览器中打开」）只留键帽，否则会把副标题挤成半截，选中的那行反而比别的行信息少。
fn hint_shows_title(title: &str) -> bool {
    let cells: usize = title.chars().map(|ch| if ch.is_ascii() { 1 } else { 2 }).sum();
    cells <= 10
}

/// Tab 调出的扩展列表：每个带范围的扩展一行，回车或再按 Tab 进入；`query` 不为空时带着它进去。
fn extension_items(engine: &Engine, query: &str) -> Vec<Item> {
    let query = query.trim();
    engine
        .scopes()
        .into_iter()
        .map(|scope| {
            let meta = crate::settings::extension_meta(&scope.id);
            let subtitle = scope
                .prefixes
                .first()
                .map(|prefix| {
                    trf!(
                        "输入 {} 加空格直接进入",
                        "Type {} and a space to jump in",
                        prefix.trim()
                    )
                })
                .unwrap_or_default();
            let (id, text) = (scope.id.clone(), query.to_string());
            Item {
                id: format!("{}:{EXTENSION_ENTRY}", scope.id),
                title: scope.label.clone(),
                subtitle,
                badge: tr("扩展", "Extensions").into(),
                action: if text.is_empty() {
                    Action::enter_scope(id)
                } else {
                    Action::new(move || Ok(Outcome::EnterScopeWith(id.clone(), text.clone())))
                },
                action_title: tr("进入", "Open").into(),
                icon: ItemIcon::Symbol {
                    name: meta.icon,
                    tint: scope.tint,
                },
                ..Item::blank()
            }
        })
        .collect()
}

/// 扩展列表里结果 id 的后半段（前半段是范围 id，Tab 靠它找到范围，见 `tab_scope`）。
const EXTENSION_ENTRY: &str = "extension";

/// 底板（`plate_top` 起、高 `plate_height`）是不是盖住了这一行的大半。滑动途中它压着新旧两行，
/// 各占一部分：过半的那一行文字用选中色，任何时刻最多一行。
fn plate_covers(plate_top: f32, plate_height: f32, row_top: f32, row_height: f32) -> bool {
    let overlap = (plate_top + plate_height).min(row_top + row_height) - plate_top.max(row_top);
    row_height > 0. && overlap > row_height / 2.
}

/// 列表的结构指纹：行和小节标题的排布只取决于这些。和上一帧一样时，上一帧量出来的行位置
/// 还能用，选中底板就按它定位；不一样就先让选中行自己画底色，下一帧再接手。
fn list_layout_key(compact: bool, items: &[Item]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    compact.hash(&mut hasher);
    for item in items {
        item.id.hash(&mut hasher);
        item.badge.hash(&mut hasher);
        item.subtitle.is_empty().hash(&mut hasher);
    }
    hasher.finish()
}

/// 结果刷新后选中哪一项。
/// - 列表刚换了一批（`fresh`：进入范围、切换筛选、改了输入）：第一条不是置顶的结果。剪贴板进来默认选中
///   最近一条，而不是排在最前的置顶记录——唤起剪贴板多半是要贴刚复制的东西；置顶的仍列在原处。
/// - 否则（同一个输入的后台刷新）：尽量保持选中原来那一项（`previous`），找不到时同样跳过置顶的。
///   输入变了也算换了一批（见 [`is_new_list`]）。
fn selection_after_refresh(items: &[Item], previous: Option<&str>, fresh: bool) -> usize {
    let first_regular = items
        .iter()
        .position(|item| !item.pinned_to_top)
        .unwrap_or(0);
    previous
        .filter(|_| !fresh)
        .and_then(|id| items.iter().position(|item| item.id == id))
        .unwrap_or(first_regular)
        .min(items.len().saturating_sub(1))
}

/// Agent 详情里看过的未读完成轮次（会话 ID → 完成轮次）。
/// 面板打开期间只记下来、不写回执：写了回执列表就按已读重排，旋钮 / 方向键滚到一半选中项会跳走。
/// 收起面板时一次性提交，下次打开再按新的已读状态排序。
#[derive(Default)]
struct ViewedCompletions {
    /// 正显示在详情里的那一轮；离开这条详情才算看过。
    current: Option<(String, String)>,
    /// 已经离开、等收起面板时提交的。
    pending: BTreeMap<String, String>,
}

impl ViewedCompletions {
    /// 详情里显示的未读轮次换成 `next`（没有未读详情时为 `None`）。换了会话，上一条记为看过。
    fn show(&mut self, next: Option<(String, String)>) {
        let session = |turn: &Option<(String, String)>| turn.as_ref().map(|(id, _)| id.clone());
        if session(&self.current) != session(&next)
            && let Some((id, revision)) = self.current.take()
        {
            self.pending.insert(id, revision);
        }
        self.current = next;
    }

    /// 收起面板：交出这次看过的全部轮次（含正在看的那条），由调用方一次写回执。
    fn finish(&mut self) -> BTreeMap<String, String> {
        self.show(None);
        std::mem::take(&mut self.pending)
    }
}

struct ActiveScope {
    scope: Scope,
    filter: usize,
}

impl ActiveScope {
    fn filter_name(&self) -> &str {
        self.scope
            .filters
            .get(self.filter)
            .map(String::as_str)
            .unwrap_or_default()
    }
}

/// 执行后要在详情区展示的结果（`Outcome::Show` / `Outcome::Message` / 出错）。
struct ResultView {
    item_id: String,
    detail: Detail,
    /// 结果来自列表之外（全局快捷键、菜单栏直接执行）：列表只显示这一项，后台刷新不替换它，
    /// 否则结果会被当前查询的列表顶掉，回车也会落到别的项上。
    pinned: bool,
}

enum FieldState {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
    /// 选中的 option 下标。
    Select(usize),
}

struct FormChoices {
    labels: Vec<SharedString>,
    selected: usize,
    color: Hsla,
}

impl ListDelegate for FormChoices {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.labels.len()
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let label = self.labels.get(index.row)?.clone();
        Some(
            ListItem::new(index.row)
                .h(px(26.))
                .px(px(5.))
                .rounded(px(4.))
                .text_size(px(13.))
                .text_color(self.color)
                .accessibility_label(label.clone())
                .check_icon(Icon::new(IconName::Check))
                .confirmed(index.row == self.selected)
                .child(div().truncate().child(label)),
        )
    }
}

struct FormState {
    item_id: String,
    form: Form,
    states: Vec<FieldState>,
    _subscriptions: Vec<Subscription>,
}

impl FormState {
    fn values(&self, cx: &App) -> ActionInput {
        let mut input = ActionInput::default();
        for (field, state) in self.form.fields.iter().zip(&self.states) {
            let value = match (state, &field.kind) {
                (FieldState::Line(input), _) => input.read(cx).value().to_string(),
                (FieldState::Area(area), _) => area.read(cx).value().to_string(),
                (FieldState::Select(ix), FieldKind::Select { options }) => options
                    .get(*ix)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default(),
                (FieldState::Select(_), _) => String::new(),
            };
            input.form.insert(field.key.clone(), value);
        }
        input
    }

    /// 文本字段里有没有字（输入即译：全空就不必执行）。
    fn has_text(&self, cx: &App) -> bool {
        self.states.iter().any(|state| match state {
            FieldState::Line(input) => !input.read(cx).value().trim().is_empty(),
            FieldState::Area(area) => !area.read(cx).value().trim().is_empty(),
            FieldState::Select(_) => false,
        })
    }

    /// 所有文本字段都是空的（连空格、换行也没有）：命令范围里再按 ⌫ 就退出范围。
    fn is_blank(&self, cx: &App) -> bool {
        self.states.iter().all(|state| match state {
            FieldState::Line(input) => input.read(cx).value().is_empty(),
            FieldState::Area(area) => area.read(cx).value().is_empty(),
            FieldState::Select(_) => true,
        })
    }

    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.states.iter().any(|state| match state {
            FieldState::Line(input) => input.read(cx).focus_handle(cx).is_focused(window),
            FieldState::Area(area) => area.read(cx).focus_handle(cx).is_focused(window),
            FieldState::Select(_) => false,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    List,
    Split,
    Form,
}

pub struct Launcher {
    engine: Engine,
    input: Entity<InputState>,
    query: String,
    scope: Option<ActiveScope>,
    items: Vec<Item>,
    selected: usize,
    /// 等原生 ⌘C 到达面板时，仍要复制双击的那一条，列表刷新可能已换了选中项。
    pending_history_copy: Option<Item>,
    /// 实际渲染在 Agent 详情里的未读轮次；收起面板时才统一记为已读。
    viewed_completions: ViewedCompletions,
    /// 会话信息默认折叠，展开只对当前选中的会话有效。
    expanded_agent_info: Option<String>,
    /// 每次发起查询加一，后台结果回来时版本不对就丢弃。
    revision: u64,
    result: Option<ResultView>,
    form: Option<FormState>,
    /// 下拉菜单的状态按元素 ID 缓存，收起面板时切换 ID，避免下次打开时残留菜单。
    form_menu_generation: u64,
    /// 刚进入范围：下一次建出输入即译的表单（翻译）时，把焦点放进表单的文本框。
    focus_form: bool,
    actions_open: bool,
    action_selected: usize,
    running: bool,
    visible: bool,
    hidden_at: Option<Instant>,
    /// 上次唤起后执行过结果，下次唤起清空。
    executed: bool,
    /// 列表刚换了一批（进入范围、切换筛选），下一次结果回来时按 [`selection_after_refresh`] 重新选默认项。
    fresh_list: bool,
    /// 面板为展示结果重新弹出的时刻（见 `RESHOW_GRACE`）；普通唤起时为 None。
    reshown_at: Option<Instant>,
    /// 最近一次唤起的时刻：唤起后的焦点核对只认自己那一次。
    shown_at: Option<Instant>,
    scroll: ScrollHandle,
    /// 渲染时记录：第 i 个结果在滚动容器里是第几个子元素（小节标题也占位）。
    row_children: Vec<usize>,
    /// 上次取文案时的语言代数（见 `sync_language`）。
    lang_generation: u64,
    window_handle: AnyWindowHandle,
    /// 搜索框当前的占位文字（随范围、索引状态变化，见 `placeholder_for`）。
    placeholder: String,
    /// 这次打开面板时插件提供的搜索框寄语（每次打开重挑一次，见 `plugins::greeting`）。
    greeting: Option<String>,
    /// 等待防抖结束的自动执行（输入即译）。被替换或丢弃即取消。
    auto_task: Option<Task<()>>,
    /// 自动执行已排队、还没开始：详情区显示加载占位。
    auto_pending: bool,
    /// 表单里原地执行的请求编号（见 [`FormRuns`]）。
    form_run: FormRuns,
    /// 范围内 ↑ 调出的历史：(历史输入，最近的在前；当前下标)。
    recall: Option<(Vec<String>, usize)>,
    /// 主结果文字的只读文本框（可选中复制），按文字缓存。
    result_text: Option<(String, Entity<TextareaState>)>,
    /// `items` 是按哪个输入查出来的：刚打字、结果还没回来时不显示「没有结果」，高度也先不动。
    items_query: String,
    /// 面板当前要的高度（pt）和那时是不是根搜索的精简形态（见 `sync_panel_size`）。
    panel_height: f32,
    panel_compact: bool,
    /// 正在进行的改尺寸动画；换目标时丢掉旧的（Task 被丢弃即取消），新的从当前尺寸接着走。
    resize_task: Option<Task<()>>,
    /// 这次唤起后已经画过一帧：之后进出范围才做变形动画（见 [`resize_transition`]）。
    settled: bool,
    /// 主搜索里按 Tab 调出了扩展列表（空输入、或没有结果时）。改输入、进范围、收起面板都会关掉。
    browse_extensions: bool,
    /// 鼠标在列表上动过：之后才显示悬停底色。只按键盘时鼠标恰好停着的那一行不该亮，
    /// 否则屏幕上同时有选中、悬停两块底色。
    pointer_active: bool,
    /// 上一帧列表的结构指纹（见 [`list_layout_key`]）。
    list_key: Option<u64>,
    /// 选中底板此刻的位置（列表内容里的纵坐标）和速度；`None` = 还没有底板，下次出现直接落在选中行上。
    plate: Option<SpringState>,
    /// 底板还在路上：上一次步进的时刻。
    plate_tick: Option<Instant>,
    /// 刚进入 / 退出范围、新内容还没回来：先不画旧列表，回来后淡入。
    entering: bool,
    /// 每次范围里的内容换了一批加一：淡入动画按它重新开始。
    content_generation: u64,
    /// 这一批内容要不要淡入：进出范围换来的才淡入；唤起时就在的内容直接显示。
    content_fade: bool,
    /// 当前范围是面板开着的时候进来的：范围标签才做展开动画；带着范围唤起时标签直接在那。
    scope_entered_live: bool,
    /// 这次唤起后有没有记过 `panel_expand`（每次唤起只记第一次出现结果）。
    expand_reported: bool,
    _refresh: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Launcher {
    pub fn new(engine: Engine, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = placeholder_for(None, engine.is_started(APPS_PROVIDER), None);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.clone()));
        let window_handle = window.window_handle();
        let launcher = cx.weak_entity();

        let subscriptions = vec![
            cx.intercept_keystrokes(move |event, window, cx| {
                // 输入框的复制键绑定优先于原始 key-down 回调，需要在绑定解析前接住模拟的 ⌘C。
                if window.window_handle() == window_handle
                    && clipboard_macos::is_history_copy_event()
                    && shortcut_matches("⌘C", &event.keystroke)
                {
                    let _ = launcher.update(cx, |this, cx| {
                        if let Some(item) = this.pending_history_copy.take()
                            && let Some(action) = item.double_click_copy.clone()
                        {
                            this.cancel_auto_run();
                            this.run(item, action, true, window, cx);
                        }
                    });
                    cx.stop_propagation();
                }
            }),
            cx.subscribe_in(&input, window, {
                let input = input.clone();
                move |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::Change = event {
                        let value = input.read(cx).value().to_string();
                        // 诊断：输入法组字中的未确认文字（marked text）范围。
                        let marked = input.update(cx, |input, cx| {
                            gpui_kit::EntityInputHandler::marked_text_range(input, window, cx)
                        });
                        crate::trace::log(format!("input change {value:?} marked={marked:?}"));
                        // 根搜索里输入法组字期间不搜（拼音字母会让结果和面板高度来回跳），上屏后再搜。
                        if marked.is_some() && this.scope.is_none() {
                            return;
                        }
                        this.on_query_changed(value, window, cx);
                    }
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                crate::trace::log(format!(
                    "window activation：active={}",
                    window.is_window_active()
                ));
                if this.visible && !window.is_window_active() {
                    // 不立刻收起：从设置、欢迎页等别的窗口唤起面板时，焦点会在窗口之间
                    // 短暂跳一下（失去又马上回来），立刻收起会让面板闪一下就没了。150 ms 后仍不在前台才收。
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            let reshown_for = this.reshown_at.map(|at| at.elapsed());
                            match on_deactivated(this.visible, window.is_window_active(), reshown_for) {
                                Deactivated::Ignore => {}
                                Deactivated::Hide => {
                                    crate::trace::log("面板失去焦点，收起");
                                    this.hide(window, cx);
                                }
                                Deactivated::Reclaim => {
                                    crate::trace::log("面板刚为结果弹出就被别的进程抢走焦点，要回来");
                                    crate::panel::show(window, cx);
                                }
                            }
                        });
                    })
                    .detach();
                }
            }),
        ];

        // 文件搜索（Spotlight）搜完就重查一次，把晚到的结果补上，不等下面每秒一次的刷新。
        let files_done = crate::providers::files::search_finished();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            while files_done.recv().await.is_ok() {
                let alive = this.update(cx, |this, cx| {
                    if this.visible && !this.running {
                        this.refresh(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let refresh = cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                let alive = window_handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if this.visible {
                                // 应用索引建完后占位文字从「正在建立应用索引…」换回常规提示。
                                this.sync_placeholder(window, cx);
                                if !this.running {
                                    this.refresh(cx);
                                }
                            }
                        })
                        .is_ok()
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });

        Self {
            engine,
            input,
            query: String::new(),
            scope: None,
            items: Vec::new(),
            selected: 0,
            pending_history_copy: None,
            viewed_completions: ViewedCompletions::default(),
            expanded_agent_info: None,
            revision: 0,
            result: None,
            form: None,
            form_menu_generation: 0,
            focus_form: false,
            actions_open: false,
            action_selected: 0,
            running: false,
            visible: false,
            hidden_at: None,
            executed: false,
            fresh_list: false,
            reshown_at: None,
            shown_at: None,
            scroll: ScrollHandle::new(),
            row_children: Vec::new(),
            lang_generation: crate::i18n::generation(),
            window_handle,
            placeholder,
            greeting: None,
            auto_task: None,
            auto_pending: false,
            form_run: FormRuns::default(),
            recall: None,
            result_text: None,
            items_query: String::new(),
            // 先记成 0：创建窗口后去掉标题栏时 AppKit 会把 frame 改掉一点，第一次唤起时按 60 重新设一次。
            panel_height: 0.,
            panel_compact: true,
            resize_task: None,
            settled: false,
            browse_extensions: false,
            pointer_active: false,
            list_key: None,
            plate: None,
            plate_tick: None,
            entering: false,
            content_generation: 0,
            content_fade: false,
            scope_entered_live: false,
            expand_reported: false,
            _refresh: refresh,
            _subscriptions: subscriptions,
        }
    }

    // ---------- 供外部（菜单栏、全局快捷键、自检）调用 ----------

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn input_is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn scope_id(&self) -> Option<&str> {
        self.scope.as_ref().map(|active| active.scope.id.as_str())
    }

    pub fn message(&self) -> Option<String> {
        self.result.as_ref().map(|result| {
            result
                .detail
                .blocks
                .iter()
                .map(|block| match block {
                    Block::Text(text)
                    | Block::Code(text)
                    | Block::Caption(text)
                    | Block::Result { text, .. } => text.clone(),
                    Block::Quote { text, .. } | Block::Markdown { text, .. } => text.clone(),
                    Block::Image(path) => path.display().to_string(),
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// 菜单栏等需要直接查询时用（同一个引擎，结果与面板一致）。
    pub fn engine(&self) -> Engine {
        self.engine.clone()
    }

    /// 图形自检用：范围、焦点位置、表单内容和结果摘要，一行打印。
    pub fn debug_state(&self, window: &Window, cx: &App) -> String {
        let focus = if self.input_is_focused(window, cx) {
            "search"
        } else if self.form.as_ref().is_some_and(|form| form.focused(window, cx)) {
            "form"
        } else {
            "none"
        };
        let form = self
            .form
            .as_ref()
            .map(|form| {
                let mut values: Vec<_> = form.values(cx).form.into_iter().collect();
                values.sort();
                format!("{values:?}")
            })
            .unwrap_or_default();
        let result = self
            .result
            .as_ref()
            .map(|result| {
                let blocks: Vec<String> = result
                    .detail
                    .blocks
                    .iter()
                    .filter_map(|block| match block {
                        Block::Text(text) | Block::Caption(text) | Block::Code(text) => {
                            Some(text.clone())
                        }
                        Block::Result { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                format!("{} | {}", result.detail.title, blocks.join(" | "))
            })
            .unwrap_or_default();
        format!(
            "scope={:?} query={:?} focus={focus} form={form} result={result:?} visible={} selected={:?} placeholder={:?}",
            self.scope_id(),
            self.query,
            self.visible,
            self.selected_item().map(|item| item.id.as_str()).unwrap_or_default(),
            self.placeholder
        )
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// 回到根视图（退出范围、清空输入与结果）。自检与带查询的 `helmp://show` 用。
    pub fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(window, cx);
        self.refresh(cx);
    }

    /// 自检用：等价于用户在输入框里敲入 `query`。
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(query.to_string(), window, cx)
        });
        self.on_query_changed(query.to_string(), window, cx);
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible {
            self.hide(window, cx);
        } else {
            // 唤起时还不知道用户要不要翻译，但之后再打 `fy ` / Tab 进翻译时面板已显示，取不到 Chrome 等的选中文字：
            // 趁用户的 App 还在前台先取一次，留给这次唤起（翻译被停用时不取，免得白白模拟 ⌘C）。
            if self.engine.scope(TRANSLATE_SCOPE).is_some() {
                crate::models::prefetch_selection();
            }
            self.show(window, cx);
        }
    }

    /// 唤起面板并直接进入某个范围（菜单栏「剪贴板历史」、⌘⇧V 等）。
    pub fn open_scope(&mut self, scope_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_scope_with(scope_id, String::new(), window, cx);
    }

    /// 唤起面板、进入范围，并把 `text` 作为范围里的初始输入（如把识别出的文字带进翻译）。
    pub fn open_scope_with(
        &mut self,
        scope_id: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 面板显示之前、用户的 App 还在前台时通知插件（翻译在这里取词）。带着文字进入的不需要取词。
        if text.is_empty() {
            self.engine.will_enter(scope_id, !self.visible);
        }
        if !self.visible {
            self.show(window, cx);
        }
        match self.engine.scope(scope_id) {
            Some(scope) => self.enter_scope(scope, text, window, cx),
            None => eprintln!("helmp: 没有名为 {scope_id} 的范围（扩展可能被停用）"),
        }
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_inner(true, window, cx);
    }

    /// `allow_reset = false`：为了展示刚执行完的结果而重新打开面板，不能按「执行过就清空」把结果清掉。
    fn show_inner(&mut self, allow_reset: bool, window: &mut Window, cx: &mut Context<Self>) {
        crate::trace::log("launcher.show");
        self.visible = true;
        agents::set_panel_visible(true);
        // 为展示结果重新弹出（allow_reset = false）时记下时刻：紧接着的焦点抖动不该把结果收起。
        self.reshown_at = (!allow_reset).then(Instant::now);
        let hidden_for = self.hidden_at.take().map(|at| at.elapsed());
        if hidden_for.is_some() && self.scope_id() == Some(agents::SCOPE_ID) {
            self.fresh_list = true;
        }
        let executed = std::mem::take(&mut self.executed);
        // 为展示结果重新弹出不算「打开」：不换寄语。
        if allow_reset {
            self.greeting = crate::providers::plugins::greeting::for_this_open();
            self.expand_reported = false;
        }
        if allow_reset && should_reset(hidden_for, reset_after(), executed) {
            crate::trace::log("reset query");
            self.reset(window, cx);
        } else if !self.query.is_empty() {
            self.input
                .update(cx, |input, cx| input.select_all(window, cx));
        }
        self.sync_language(window, cx);
        self.sync_placeholder(window, cx);
        // 唤起的那一下直接是最终尺寸；鼠标恰好停着的那一行也不亮（动了才算）。
        self.settled = false;
        self.pointer_active = false;
        self.entering = false;
        self.content_fade = false;
        self.scope_entered_live = false;
        self.sync_panel_size(window, cx);
        crate::panel::show(window, cx);
        self.input.read(cx).focus_handle(cx).focus(window, cx);
        self.refresh(cx);
        cx.notify();
        self.check_focus_after_show(window, cx);
    }

    /// 唤起后核对面板有没有真的拿到键盘，没有就退回非激活面板并上报（见 `panel::verify_focus`）。
    fn check_focus_after_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown_at = Instant::now();
        self.shown_at = Some(shown_at);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(crate::panel::FOCUS_CHECK_DELAY).await;
            let _ = this.update_in(cx, |this, window, _| {
                // 这期间收起过、或又唤起了一次（由那次自己核对）就不管。
                if !this.visible || this.shown_at != Some(shown_at) {
                    return;
                }
                let before = crate::panel::focus_state(window);
                let check = crate::panel::verify_focus(window);
                if check != crate::panel::FocusCheck::Ok {
                    crate::telemetry::panel_focus_failed(check, this.scope_id(), &before);
                }
            });
            // 退回了非激活面板的，过一会儿再看 Helmp 是否晚到地被激活了，是就改回激活型（输入法要组字）。
            cx.background_executor().timer(crate::panel::LATE_ACTIVATION_DELAY).await;
            let _ = this.update_in(cx, |this, window, _| {
                if this.visible && this.shown_at == Some(shown_at) {
                    crate::panel::restore_activating_if_active(window);
                }
            });
        })
        .detach();
    }

    pub fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::trace::log("launcher.hide");
        self.visible = false;
        self.pending_history_copy = None;
        agents::set_panel_visible(false);
        crate::models::discard_prefetched_selection();
        agents::mark_read_batch(self.viewed_completions.finish());
        self.expanded_agent_info = None;
        self.actions_open = false;
        self.browse_extensions = false;
        self.entering = false;
        self.settled = false;
        self.form_menu_generation += 1;
        self.hidden_at = Some(Instant::now());
        crate::panel::hide(window);
        // 收起后缩回一行：下次唤起多半是新的搜索，从一行开始；保留了输入的话唤起后再长回去。
        self.sync_panel_size(window, cx);
        cx.notify();
    }

    // ---------- 状态变化 ----------

    fn mark_list_read(&mut self, cx: &mut Context<Self>) {
        let unread = self.items.iter().filter_map(|item| {
            let completion = item.completion.as_ref().filter(|completion| completion.unread)?;
            Some((item.id.clone(), completion.revision.clone()))
        });
        if agents::mark_read_batch(unread) {
            self.refresh(cx);
        }
    }

    fn sync_completion_view(&mut self) {
        let item = self.selected_item().filter(|_| {
            self.visible && !self.fresh_list && self.scope_id() == Some(agents::SCOPE_ID)
        });
        let next = item.and_then(|item| {
            let completion = item
                .completion
                .as_ref()
                .filter(|completion| completion.unread)?;
            item.detail.as_ref()?;
            Some((item.id.clone(), completion.revision.clone()))
        });
        self.viewed_completions.show(next);
    }

    /// 界面语言切换后（在设置窗口里切的，那时面板已隐藏），唤起时重取构造时固定下来的文案：
    /// 搜索框占位，以及当前范围的标签、占位与筛选名（筛选按下标保持不变）。结果随后由 `refresh` 重查。
    fn sync_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = crate::i18n::generation();
        if generation == self.lang_generation {
            return;
        }
        self.lang_generation = generation;
        if let Some(active) = self.scope.as_mut()
            && let Some(scope) = self.engine.scope(&active.scope.id)
        {
            active.scope = scope;
        }
        self.sync_placeholder(window, cx);
    }

    /// 按当前范围和索引状态更新搜索框占位文字；没变就不动输入框。
    fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = placeholder_for(
            self.scope
                .as_ref()
                .map(|active| active.scope.placeholder.as_str()),
            self.engine.is_started(APPS_PROVIDER),
            self.greeting.as_deref(),
        );
        if want != self.placeholder {
            self.placeholder = want.clone();
            self.input
                .update(cx, |input, cx| input.set_placeholder(want, window, cx));
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.query.clear();
        self.scope = None;
        self.selected = 0;
        self.result = None;
        self.form = None;
        self.actions_open = false;
        self.browse_extensions = false;
        self.entering = false;
        self.recall = None;
        self.cancel_auto_run();
        self.sync_placeholder(window, cx);
    }

    fn on_query_changed(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if value == self.query {
            return;
        }
        if self.scope.is_none()
            && let Some((scope, rest)) = self.engine.resolve_prefix(&value)
        {
            // 输入了范围前缀（如「cb 」）：进入范围，把前缀从输入框里拿掉。
            self.engine.will_enter(&scope.id, false);
            self.enter_scope(scope, rest, window, cx);
            return;
        }
        // 用户自己改了输入，就不再处于「↑ 翻历史」中。
        self.recall = None;
        self.query = value;
        self.result = None;
        self.actions_open = false;
        self.browse_extensions = false;
        self.selected = 0;
        self.refresh(cx);
    }

    fn enter_scope(
        &mut self,
        scope: Scope,
        rest: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::trace::log(format!("enter scope {}", scope.id));
        self.scope = Some(ActiveScope { scope, filter: 0 });
        self.result = None;
        self.form = None;
        self.actions_open = false;
        self.browse_extensions = false;
        // 眼前还是进来之前的列表：范围里的结果回来前先不画它（见 `entering`）。
        // 带着范围唤起时面板还没出现，没有「眼前的旧列表」，内容直接出现、不淡入。
        self.entering = self.visible && self.settled;
        self.scope_entered_live = self.entering;
        self.selected = 0;
        self.fresh_list = true;
        self.recall = None;
        self.query = rest.clone();
        self.sync_placeholder(window, cx);
        self.input
            .update(cx, |input, cx| input.set_value(rest, window, cx));
        self.input.read(cx).focus_handle(cx).focus(window, cx);
        self.focus_form = true;
        self.refresh(cx);
    }

    fn exit_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::trace::log("exit scope");
        self.scope = None;
        self.result = None;
        self.form = None;
        self.entering = self.visible && self.settled;
        self.selected = 0;
        self.recall = None;
        self.cancel_auto_run();
        self.query.clear();
        self.focus_form = false;
        self.sync_placeholder(window, cx);
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        // 焦点可能在刚丢掉的表单里，回到搜索框。
        self.input.read(cx).focus_handle(cx).focus(window, cx);
        self.refresh(cx);
    }

    /// Tab：选中的是要输入内容的命令（`opens_scope`，如 flomo）就进入它自己的范围；否则进入选中项
    /// 所属插件的范围（如在首页选中「翻译」「剪贴板历史」，或某条剪贴板记录）。
    fn tab_scope(&self) -> Option<Scope> {
        let item = self.selected_item()?;
        match &item.opens_scope {
            Some(id) => self.engine.scope(id),
            None => self.engine.scope(provider_of(&item.id)?),
        }
    }

    /// 当前是命令范围、选中的就是这个命令自己的表单（范围 id 就是结果 id），且表单全空。
    fn own_form_is_blank(&self, cx: &App) -> bool {
        self.form.as_ref().is_some_and(|form| {
            self.scope_id() == Some(form.item_id.as_str()) && form.is_blank(cx)
        })
    }

    /// 范围内 ↑（`older = true`）/ ↓ 翻历史输入。返回是否处理了这次按键。
    fn step_recall(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(scope_id) = self.scope_id() else {
            return false;
        };
        let next = match (&self.recall, older) {
            // 只在输入框为空时开始翻：已经打了字，↑ 还是普通的上移。
            (None, true) if self.query.is_empty() => {
                let list = self.engine.recall(scope_id);
                if list.is_empty() {
                    return false;
                }
                self.recall = Some((list, 0));
                Some(0)
            }
            (None, _) => return false,
            (Some((list, at)), true) => Some((at + 1).min(list.len() - 1)),
            (Some((_, 0)), false) => None,
            (Some((_, at)), false) => Some(at - 1),
        };
        let text = match (next, &mut self.recall) {
            (Some(at), Some((list, current))) => {
                *current = at;
                list[at].clone()
            }
            _ => {
                // 翻回最新之后再 ↓：回到空输入。
                self.recall = None;
                String::new()
            }
        };
        // 先改 query 再改输入框：输入框的 Change 事件看到值没变，不会把翻历史的状态清掉。
        self.query = text.clone();
        self.result = None;
        self.selected = 0;
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.refresh(cx);
        true
    }

    /// 后台查询；结果回来时若 revision 已过期则丢弃。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        let engine = self.engine.clone();
        let query = self.query.clone();
        let scope = self
            .scope
            .as_ref()
            .map(|active| (active.scope.id.clone(), active.filter_name().to_string()));
        let window_handle = self.window_handle;
        let items_query = query.clone();
        let browse = self.browse_extensions;
        let root = scope.is_none();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let items = cx
                .background_spawn(async move {
                    match scope {
                        Some((scope, filter)) => engine.query_scoped(&scope, &query, &filter),
                        // 按 Tab 调出的扩展列表（空输入，或这个输入没有结果）。
                        None if browse => extension_items(&engine, &query),
                        // 根搜索空输入只有一行搜索栏：不再出首页推荐（CARM-862）。
                        None if query.trim().is_empty() => Vec::new(),
                        None => engine.query(&query),
                    }
                })
                .await;
            let _ = window_handle.update(cx, |_, window, cx| this.update(cx, |this, cx| {
                if this.revision != revision {
                    return;
                }
                // 这次进出范围的结果到了：不管下面用不用，列表都不再空着等。
                if std::mem::take(&mut this.entering) {
                    this.content_generation += 1;
                    this.content_fade = true;
                }
                if this.result.as_ref().is_some_and(|result| result.pinned) {
                    // 正在展示列表外的结果（见 `ResultView::pinned`），不替换列表。
                    return;
                }
                crate::trace::log(format!(
                    "results query={:?} count={} top={:?}",
                    this.query,
                    items.len(),
                    items.first().map(|item| item.title.as_str())
                ));
                // 同一个输入的后台刷新尽量保持选中同一个结果；换了一批（进入范围、切换筛选、改了输入）
                // 就选默认项（剪贴板跳过置顶的），并回到列表顶部。
                let selected_id = this.items.get(this.selected).map(|item| item.id.clone());
                let fresh = is_new_list(
                    std::mem::take(&mut this.fresh_list),
                    &this.items_query,
                    &items_query,
                );
                if this.visible && this.scope.is_none() && !items.is_empty() && !this.expand_reported {
                    this.expand_reported = true;
                    crate::telemetry::panel_expanded(items.len());
                }
                // 根搜索里同一个输入的刷新：晚到的小节（文件）排到末尾，眼前的行不动。
                this.items = if root && !fresh {
                    keep_section_order(&this.items, items)
                } else {
                    items
                };
                this.items_query = items_query;
                this.selected =
                    selection_after_refresh(&this.items, selected_id.as_deref(), fresh);
                if fresh {
                    this.scroll.set_offset(point(px(0.), px(0.)));
                }
                // 结果一到就建表单状态（不等下一帧渲染）：输入即译的防抖从这里开始计时。
                this.sync_form(window, cx);
                cx.notify();
            }));
        })
        .detach();
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let last = self.items.len() - 1;
        self.selected = self.selected.saturating_add_signed(delta).min(last);
        self.actions_open = false;
        self.pointer_active = false;
        if let Some(&child) = self.row_children.get(self.selected) {
            self.scroll.scroll_to_item(child);
        }
        cx.notify();
    }

    fn selected_item(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    /// 根搜索的精简形态：不在范围里、也没有在展示执行结果（见模块说明）。
    fn compact(&self) -> bool {
        self.scope.is_none() && self.result.is_none()
    }

    /// 面板此刻该多高：精简形态按内容算（见 `compact_height`），否则是完整的 520。收起时一行。
    fn wanted_height(&self) -> f32 {
        if !self.visible {
            return SEARCH_BAR_HEIGHT;
        }
        if !self.compact() {
            return PANEL_MAX_HEIGHT;
        }
        let menu_rows = self.actions_open.then(|| self.menu_actions().len());
        compact_height(
            self.query.trim().is_empty() && !self.browse_extensions,
            self.items_query == self.query,
            section_count(&self.items),
            self.items.len(),
            menu_rows,
            self.panel_height,
        )
    }

    /// 根搜索里只动画高度；进出范围时宽高一起变（见 [`resize_transition`]）。改 frame 要在窗口 update 之外做。
    fn sync_panel_size(&mut self, window: &Window, cx: &mut Context<Self>) {
        let height = self.wanted_height();
        let compact = self.compact() || !self.visible;
        if height == self.panel_height && compact == self.panel_compact {
            return;
        }
        let duration = match resize_transition(self.visible, self.settled, self.panel_compact, compact) {
            Resize::Jump => Duration::ZERO,
            Resize::Height => crate::motion::FAST,
            Resize::Morph => crate::motion::BASE,
        };
        if !(SEARCH_BAR_HEIGHT..=PANEL_MAX_HEIGHT).contains(&height) {
            crate::telemetry::panel_resize_failed(&format!("目标高度越界：{height}"));
            return;
        }
        let Some(ns_window) = crate::panel::ns_window(window) else {
            crate::telemetry::panel_resize_failed("拿不到 NSWindow");
            return;
        };
        self.panel_compact = compact;
        self.panel_height = height;
        let width = if compact { COMPACT_WIDTH } else { PANEL_WIDTH };
        let target = objc2_foundation::NSSize::new(f64::from(width), f64::from(height));
        let animated = crate::motion::enabled();
        self.resize_task = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            // 从此刻的实际尺寸出发：上一段动画没走完就换了目标（进范围途中按 Esc）时原路折返，不先跳到终点。
            let from = ns_window.frame().size;
            let start = Instant::now();
            while let Some(eased) = crate::motion::progress(start.elapsed(), duration, animated) {
                let lerp = |a: f64, b: f64| (a + (b - a) * eased).round();
                let size = objc2_foundation::NSSize::new(
                    lerp(from.width, target.width),
                    lerp(from.height, target.height),
                );
                crate::panel::set_size(&ns_window, size);
                cx.background_executor().timer(crate::motion::FRAME).await;
            }
            let actual = crate::panel::set_size(&ns_window, target);
            crate::trace::log(format!(
                "panel size={}x{}",
                actual.width, actual.height
            ));
            if (actual.width - target.width).abs() > 0.5
                || (actual.height - target.height).abs() > 0.5
            {
                crate::telemetry::panel_resize_failed(&format!("要 {target:?}，实际 {actual:?}"));
            }
        }));
    }

    fn layout(&self) -> Layout {
        if self.compact() {
            // 根搜索只有列表：不显示右侧详情栏（详情在扩展里看）。
            return Layout::List;
        }
        match self.selected_item() {
            Some(item) if item.form.is_some() => Layout::Form,
            _ if self.result.is_some() || self.items.iter().any(|item| item.detail.is_some()) => {
                Layout::Split
            }
            _ => Layout::List,
        }
    }

    /// 选中项带表单时，为它建立输入框状态；换了选中项就重建。
    fn sync_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 表单重建（如 ↑ 调出历史、换了结果）前焦点在表单里：新表单接着拿焦点，否则焦点会落空。
        let had_focus = self
            .form
            .as_ref()
            .is_some_and(|form| form.focused(window, cx));
        let Some(item) = self.items.get(self.selected) else {
            self.drop_form(had_focus, window, cx);
            return;
        };
        let Some(form) = item.form.clone() else {
            self.drop_form(had_focus, window, cx);
            return;
        };
        if self
            .form
            .as_ref()
            .is_some_and(|state| state.item_id == item.id)
        {
            return;
        }
        let states: Vec<FieldState> = form
            .fields
            .iter()
            .map(|field| match &field.kind {
                FieldKind::Text {
                    placeholder,
                    multiline: true,
                } => {
                    let placeholder = placeholder.clone();
                    let value = field.value.clone();
                    FieldState::Area(cx.new(|cx| {
                        let mut area = TextareaState::new(window, cx).placeholder(placeholder);
                        area.set_value(value, window, cx);
                        area
                    }))
                }
                FieldKind::Text {
                    placeholder,
                    multiline: false,
                } => {
                    let placeholder = placeholder.clone();
                    let value = field.value.clone();
                    FieldState::Line(cx.new(|cx| {
                        let mut input = InputState::new(window, cx).placeholder(placeholder);
                        input.set_value(value, window, cx);
                        input
                    }))
                }
                FieldKind::Secret { placeholder } => {
                    let placeholder = placeholder.clone();
                    let value = field.value.clone();
                    FieldState::Line(cx.new(|cx| {
                        let mut input = InputState::new(window, cx)
                            .placeholder(placeholder)
                            .masked(true);
                        input.set_value(value, window, cx);
                        input
                    }))
                }
                FieldKind::Select { options } => FieldState::Select(
                    options
                        .iter()
                        .position(|(_, value)| *value == field.value)
                        .unwrap_or(0),
                ),
            })
            .collect();
        // 输入即译：多行文本框里改字也要防抖重跑（搜索框的变化走 on_query_changed → 表单重建）。
        let auto_run = item.auto_run;
        let item_id = item.id.clone();
        let subscriptions = if auto_run {
            states
                .iter()
                .filter_map(|state| match state {
                    FieldState::Area(area) => Some(cx.subscribe_in(
                        area,
                        window,
                        |this, _, event: &InputEvent, window, cx| {
                            if let InputEvent::Change = event {
                                // 在表单里改了字就不再处于「翻历史」状态，↑↓ 回到移动光标。
                                this.recall = None;
                                this.schedule_auto_run(window, cx);
                                cx.notify();
                            }
                        },
                    )),
                    FieldState::Line(_) | FieldState::Select(_) => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        let own_form = self.scope_id() == Some(item_id.as_str());
        self.form = Some(FormState {
            item_id,
            form,
            states,
            _subscriptions: subscriptions,
        });
        // 输入即译的表单（翻译）、命令范围里这个命令自己的表单（flomo，范围 id 就是结果 id）：
        // 进入范围后文字直接打在表单的文本框里，不用再点一下。
        if (std::mem::take(&mut self.focus_form) && (auto_run || own_form)) || had_focus {
            self.focus_form_field(window, cx);
        }
        if auto_run {
            self.schedule_auto_run(window, cx);
        }
    }

    fn drop_form(&mut self, had_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        if had_focus {
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// 把焦点放进表单的第一个文本框；没有文本框时留在搜索框。
    fn focus_form_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else {
            return;
        };
        for state in &form.states {
            match state {
                // 光标放到文末（顺带聚焦）：↑ 调出的历史接着往后打，而不是插到开头。
                FieldState::Area(area) => {
                    area.update(cx, |area, cx| {
                        let end = end_position(&area.value());
                        area.set_cursor_position(end, window, cx);
                    });
                    return;
                }
                FieldState::Line(input) => {
                    input.update(cx, |input, cx| {
                        let end = end_position(&input.value());
                        input.set_cursor_position(end, window, cx);
                    });
                    return;
                }
                FieldState::Select(_) => {}
            }
        }
    }

    /// 输入即译：（重新）开始防抖计时，到点后在表单里原地执行主操作。表单里没有字就只清掉旧结果。
    fn schedule_auto_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_auto_run();
        let Some(item) = self.selected_item().filter(|item| item.auto_run) else {
            return;
        };
        let Some(form) = self.form.as_ref().filter(|form| form.item_id == item.id) else {
            return;
        };
        let item_id = item.id.clone();
        let has_text = form.has_text(cx);
        if self
            .result
            .as_ref()
            .is_some_and(|result| result.item_id == item_id)
        {
            self.result = None;
        }
        // 表单内容变了：还在路上的那次请求是按旧内容发的，回来也不能显示（见 `FormRuns`）。
        self.form_run.supersede();
        self.running = false;
        if !has_text {
            return;
        }
        crate::trace::log(format!("auto-run scheduled {item_id}"));
        self.auto_pending = true;
        let window_handle = window.window_handle();
        self.auto_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            cx.background_executor().timer(AUTO_RUN_DELAY).await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this.auto_pending {
                        return;
                    }
                    this.auto_pending = false;
                    let Some(item) = this
                        .selected_item()
                        .filter(|item| item.id == item_id)
                        .cloned()
                    else {
                        return;
                    };
                    crate::trace::log(format!("auto-run {}", item.id));
                    let action = item.action.clone();
                    this.run(item, action, false, window, cx);
                });
            });
        }));
    }

    fn cancel_auto_run(&mut self) {
        self.auto_task = None;
        self.auto_pending = false;
    }

    /// 详情区该不该显示加载占位：选中的表单项正在（或即将）原地执行，还没有结果。
    fn loading(&self) -> bool {
        let Some(item) = self.selected_item() else {
            return false;
        };
        item.form.is_some()
            && (self.auto_pending || self.running)
            && !self
                .result
                .as_ref()
                .is_some_and(|result| result.item_id == item.id)
    }

    // ---------- 执行 ----------

    /// 直接执行一个项（菜单栏、全局快捷键）：与面板里回车同一条路径，
    /// 需要展示的结果（Message / Show / 出错）会打开面板显示。
    pub fn run_item(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let action = item.action.clone();
        self.run(item, action, true, window, cx);
    }

    /// 展示一个外来的项并执行它（agent 的确认请求，见 src/mcp/ipc.rs）：与 `run_item` 相同，
    /// 只是不记进「最近使用」。
    pub fn present(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let action = item.action.clone();
        self.run(item, action, false, window, cx);
    }

    pub fn execute_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        // 已经有结果（如译文、识别结果）时，回车执行结果的主操作（复制），而不是重新运行。
        let action = match self.result_actions().and_then(|actions| actions.first()) {
            Some(primary) => primary.action.clone(),
            None => item.action.clone(),
        };
        // 还在等防抖就按了回车：不等了，马上执行。
        self.cancel_auto_run();
        self.run(item, action, true, window, cx);
    }

    fn double_click_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        if item.double_click_copy.is_none() {
            self.execute_selected(window, cx);
            return;
        }
        let native_window = crate::panel::ns_window(window);
        self.pending_history_copy = Some(item);
        // 原生按键会重新进入 GPUI 的输入回调，先退出当前鼠标回调再发。
        cx.spawn_in(window, async move |this, cx| {
            let result = native_window
                .ok_or_else(|| {
                    anyhow::anyhow!(tr("无法取得面板窗口", "Couldn’t access the launcher window"))
                })
                .and_then(|window| clipboard_macos::dispatch_history_copy(&window));
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(item) = this.pending_history_copy.take() {
                    let message = match result {
                        Ok(()) => tr("面板未处理 ⌘C", "The launcher didn’t handle ⌘C").into(),
                        Err(err) => format!("{err:#}"),
                    };
                    let action = Action::new(move || Err(anyhow::anyhow!("{message}")));
                    this.run(item, action, false, window, cx);
                }
            });
        })
        .detach();
    }

    /// 选中项当前展示的结果自带的操作（第一个是回车的主操作）。
    fn result_actions(&self) -> Option<&[NamedAction]> {
        let result = self.result.as_ref()?;
        let item = self.selected_item()?;
        (result.item_id == item.id && !result.detail.actions.is_empty())
            .then_some(result.detail.actions.as_slice())
    }

    /// 执行一个动作。`record`：记进「最近使用」（输入即译的自动执行不记，否则每敲一句都是一条）。
    fn run(
        &mut self,
        item: Item,
        action: crate::provider::Action,
        record: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::trace::log(format!("execute {} ({})", item.title, item.id));
        self.actions_open = false;
        // 「重试」「再试一次」：重新执行这个结果的主操作（表单里带着当前表单值原地重跑）。
        let action = if action.is_rerun() {
            item.action.clone()
        } else {
            action
        };
        if record && !item.id.starts_with("recent:") {
            crate::history::record(&item, &self.query, self.scope_id());
        }
        // 输入即译的自动执行（record = false）不算一次使用。
        if record {
            crate::telemetry::used(provider_of(&item.id).unwrap_or_default());
        }

        // 只有提交表单本身（回车运行）才在原地显示结果；结果上的操作（复制、替换）要先隐藏面板，
        // 让后续的 ⌘V 等落到用户原来的 App。
        let in_form = action == item.action
            && self
                .form
                .as_ref()
                .is_some_and(|form| form.item_id == item.id);
        let input = match &self.form {
            Some(form) if in_form => form.values(cx),
            _ => ActionInput::default(),
        };
        // 表单视图在原地显示结果、标记了 keep_open 的动作原地刷新，都不隐藏面板；其他情况先隐藏再在后台执行。
        let keep_open = action.keeps_open();
        let panel_hidden_at = if in_form || keep_open {
            self.running = true;
            cx.notify();
            None
        } else {
            let was_visible = self.visible;
            self.hide(window, cx);
            was_visible.then(Instant::now)
        };
        let form_run = if in_form { self.form_run.start() } else { 0 };
        // 结果要展示在列表之外的项上（全局快捷键、菜单栏直接执行）。
        let foreign = !self.items.iter().any(|listed| listed.id == item.id);

        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let outcome = cx
                .background_spawn(async move { action.run_with(&input) })
                .await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if in_form && !this.form_run.is_current(form_run) {
                        // 输入即译：这是被后来的输入取代的旧请求，结果作废。
                        return;
                    }
                    this.running = false;
                    let detail = match outcome {
                        Ok(Outcome::Done) if keep_open => {
                            this.refresh(cx);
                            return;
                        }
                        Ok(Outcome::Done) => {
                            this.executed = true;
                            if this.visible {
                                this.hide(window, cx);
                            }
                            return;
                        }
                        Ok(Outcome::EnterScope(scope)) => {
                            this.open_scope(&scope, window, cx);
                            return;
                        }
                        Ok(Outcome::EnterScopeWith(scope, text)) => {
                            if this.scope_id() == Some(scope.as_str()) {
                                this.exit_scope(window, cx);
                            }
                            this.open_scope_with(&scope, text, window, cx);
                            return;
                        }
                        Ok(Outcome::Dismiss) => {
                            this.result = None;
                            cx.notify();
                            return;
                        }
                        Ok(Outcome::OpenSettingsPage(page)) => {
                            this.executed = true;
                            cx.defer(move |cx| crate::settings::open_page(cx, page));
                            return;
                        }
                        Ok(Outcome::Capture(mode)) => {
                            this.executed = true;
                            // 面板已在执行前收起；截图界面要开新窗口，推迟到本次更新结束。
                            cx.defer(move |cx| crate::capture::open(mode, panel_hidden_at, cx));
                            return;
                        }
                        Ok(Outcome::Notes(request)) => {
                            let keep = keep_open;
                            if !keep {
                                this.executed = true;
                            }
                            let weak = cx.entity().downgrade();
                            cx.defer(move |cx| {
                                crate::providers::notes::handle(request, cx);
                                if keep {
                                    let _ = weak.update(cx, |launcher, cx| launcher.refresh(cx));
                                }
                            });
                            return;
                        }
                        Ok(Outcome::Quit) => {
                            this.executed = true;
                            cx.defer(|cx| cx.quit());
                            return;
                        }
                        Ok(Outcome::Show(detail)) => detail,
                        Ok(Outcome::Message(message)) => Detail {
                            title: item.title.clone(),
                            icon: item.icon.clone(),
                            blocks: vec![Block::Text(message)],
                            ..Detail::default()
                        },
                        Err(err) => Detail {
                            title: trf!("「{}」执行失败", "“{}” failed", item.title),
                            icon: item.icon.clone(),
                            blocks: vec![Block::Code(format!("{err:#}"))],
                            ..Detail::default()
                        },
                    };
                    if !this.visible {
                        this.show_inner(false, window, cx);
                    }
                    let pinned = foreign && !this.items.iter().any(|listed| listed.id == item.id);
                    if pinned {
                        this.items = vec![item.clone()];
                        this.selected = 0;
                    }
                    this.result = Some(ResultView {
                        item_id: item.id.clone(),
                        detail,
                        pinned,
                    });
                    // 看完结果再关掉面板，下次唤起就是新任务。
                    this.executed = true;
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn menu_actions(&self) -> Vec<NamedAction> {
        let Some(item) = self.selected_item() else {
            return Vec::new();
        };
        let mut actions = match self.result_actions() {
            Some(result_actions) => {
                let mut actions = result_actions.to_vec();
                if let Some(primary) = actions.first_mut() {
                    primary.shortcut = Some("↵".into());
                }
                // 原命令仍可再跑一次。
                actions.push(NamedAction::new(
                    trf!(
                        "再次{}",
                        "{} Again",
                        if item.form.is_some() {
                            tr("运行", "Run")
                        } else {
                            item.action_title.as_str()
                        }
                    ),
                    None,
                    item.action.clone(),
                ));
                actions
            }
            None => vec![NamedAction::new(
                item.action_title.clone(),
                Some("↵"),
                item.action.clone(),
            )],
        };
        actions.extend(item.actions.iter().cloned());
        actions
    }

    fn run_named(&mut self, action: NamedAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        self.cancel_auto_run();
        self.run(item, action.action, true, window, cx);
    }

    // ---------- 按键 ----------

    /// 图形自检用：把一个功能键（Tab、Esc、方向键、⌘K 等）直接交给面板的按键处理。
    pub fn simulate_key(&mut self, keystroke: Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let event = KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        };
        self.on_key_down(&event, window, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI 在拦截键绑定后仍可能分发原始按键，避免再次执行手动复制。
        if clipboard_macos::is_history_copy_event() {
            cx.stop_propagation();
            return;
        }
        // 在捕获阶段拦截：单行 Input 会吞掉 ↑↓，这里先于它处理。
        let keystroke = &event.keystroke;
        let mods = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        crate::trace::log(format!(
            "key down {key:?} char={:?} modified={}",
            keystroke.key_char,
            mods.modified()
        ));

        if self.actions_open {
            let actions = self.menu_actions();
            match key {
                "up" => self.action_selected = self.action_selected.saturating_sub(1),
                "down" => {
                    self.action_selected =
                        (self.action_selected + 1).min(actions.len().saturating_sub(1))
                }
                "enter" => {
                    if let Some(action) = actions.get(self.action_selected).cloned() {
                        self.run_named(action, window, cx);
                    }
                }
                "escape" => self.actions_open = false,
                "k" if mods.platform => self.actions_open = false,
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if key == "," && mods.platform && !mods.shift && !mods.alt && !mods.control {
            self.hide(window, cx);
            // 推迟到本次更新结束：设置窗口会读引擎等全局状态，不能在启动器更新中途打开。
            cx.defer(crate::settings::open);
            cx.stop_propagation();
            return;
        }

        if key == "k" && mods.platform && !mods.shift && !mods.alt && !mods.control {
            if self.selected_item().is_some() {
                self.actions_open = true;
                self.action_selected = 0;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        // ⌘, 打开 Helmp 设置（面板右下角有提示）。菜单栏菜单的快捷键只在菜单展开时生效，面板里要自己接。
        if key == "," && mods.platform && !mods.shift && !mods.alt && !mods.control {
            self.executed = true;
            self.hide(window, cx);
            // 推迟到本次更新结束：设置窗口会读引擎等全局状态，不能在启动器更新中途打开。
            cx.defer(crate::settings::open);
            cx.stop_propagation();
            return;
        }

        let form_focused = self
            .form
            .as_ref()
            .is_some_and(|form| form.focused(window, cx));
        // ⌘C / ⌘X / ⌘V / ⌘A / ⌘Z 在有选中文字或焦点在表单里时属于文字编辑，不当作结果的快捷键。
        let editing = mods.platform
            && !mods.shift
            && !mods.alt
            && !mods.control
            && matches!(key, "c" | "x" | "v" | "a" | "z")
            && (form_focused || self.input.read(cx).is_copyable());

        // 次级操作自带的快捷键（如 ⌘↵、⌘⇧C），结果的操作优先。
        if mods.modified()
            && !editing
            && let Some(action) = self
                .result_actions()
                .unwrap_or_default()
                .iter()
                .chain(
                    self.selected_item()
                        .into_iter()
                        .flat_map(|item| item.actions.iter()),
                )
                .find(|action| {
                    action
                        .shortcut
                        .as_deref()
                        .is_some_and(|s| shortcut_matches(s, keystroke))
                })
                .cloned()
        {
            self.run_named(action, window, cx);
            cx.stop_propagation();
            return;
        }

        // 范围内输入框为空时 ↑ 调出历史输入（翻译过的原文），↓ 往回翻。
        // 焦点在空的翻译文本框里时也能翻（进入翻译后焦点默认就在那里）。
        let form_empty = !self.form.as_ref().is_some_and(|form| form.has_text(cx));
        if !mods.modified()
            && (!form_focused || form_empty || self.recall.is_some())
            && self.selected == 0
            && matches!(key, "up" | "down")
            && self.step_recall(key == "up", window, cx)
        {
            cx.stop_propagation();
            return;
        }

        match key {
            "up" if !mods.modified() && !form_focused => self.select(-1, cx),
            "down" if !mods.modified() && !form_focused => self.select(1, cx),
            // 多行文本框里 ⇧↵ 换行，↵ 提交。
            "enter" if mods.shift && form_focused => return,
            "enter" if !mods.platform && !mods.alt && !mods.control => {
                self.execute_selected(window, cx)
            }
            // 首页 / 全局搜索：Tab 进入选中项所属的扩展（如「翻译」「剪贴板历史」）或选中命令自己的范围
            // （flomo、gh 这类要输入内容的插件命令）。范围里选中的也是命令入口（如 MCP 范围里的工具）时同样进入。
            "tab"
                if !mods.modified()
                    && !form_focused
                    && (self.scope.is_none()
                        || self
                            .selected_item()
                            .is_some_and(|item| item.opens_scope.is_some())) =>
            {
                let Some(scope) = self.tab_scope() else {
                    // 没有可进的扩展（空输入，或这个输入没有结果）：列出全部扩展，再按 Tab / 回车进入。
                    // 搜索栏右边的「Tab 扩展」和「没有结果 · 按 Tab…」说的就是这一下。
                    if self.scope.is_none() && self.items.is_empty() && !self.browse_extensions {
                        self.browse_extensions = true;
                        self.fresh_list = true;
                        crate::telemetry::extensions_browsed(self.query.trim().is_empty());
                        self.refresh(cx);
                        cx.stop_propagation();
                    }
                    return;
                };
                // 从扩展列表进去：把已经打的字带进范围。
                let rest = if self.browse_extensions {
                    self.query.trim().to_string()
                } else {
                    String::new()
                };
                self.engine.will_enter(&scope.id, false);
                self.enter_scope(scope, rest, window, cx);
            }
            "tab" if !mods.modified() && !form_focused => {
                let Some(active) = self
                    .scope
                    .as_mut()
                    .filter(|active| active.scope.filters.len() > 1)
                else {
                    return;
                };
                active.filter = (active.filter + 1) % active.scope.filters.len();
                self.selected = 0;
                self.fresh_list = true;
                self.refresh(cx);
            }
            "escape" if !mods.modified() => match on_escape(
                self.result.is_some(),
                self.scope_id(),
                self.browse_extensions,
            ) {
                Escape::DismissResult => {
                    if self.result.take().is_some_and(|result| result.pinned) {
                        // 列表里只剩那一项，回到当前查询的正常结果。
                        self.refresh(cx);
                    }
                    cx.notify();
                }
                Escape::ExitScope => self.exit_scope(window, cx),
                Escape::CloseExtensions => {
                    self.browse_extensions = false;
                    self.selected = 0;
                    self.refresh(cx);
                }
                Escape::Hide => {
                    if self.scope.is_some() {
                        // 在剪贴板里按 Esc 收起：这次用剪贴板的事结束了，下次唤起从主搜索开始，
                        // 而不是又回到剪贴板（⌘⇧V 照样直接进剪贴板）。
                        self.executed = true;
                    }
                    self.hide(window, cx);
                }
            },
            // 范围里删空了再按 ⌫ 退出范围。命令范围的焦点在命令自己的表单里（flomo）：表单也全空时同样退出
            // （翻译的文本框不算：那里 ⌫ 只是删字）。
            "backspace"
                if self.scope.is_some()
                    && self.query.is_empty()
                    && (!form_focused || self.own_form_is_blank(cx)) =>
            {
                self.exit_scope(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// 文本末尾的（行, 列）位置，列按 UTF-16 计（与输入框的 Position 一致）。
fn end_position(text: &str) -> Position {
    let line = text.matches('\n').count();
    let last = text.rsplit('\n').next().unwrap_or_default();
    Position::new(
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(last.encode_utf16().count()).unwrap_or(u32::MAX),
    )
}

/// `⌘⇧C`、`⌘↵`、`⌥↵` 这类显示用快捷键是否与按下的键一致。
fn shortcut_matches(shortcut: &str, keystroke: &Keystroke) -> bool {
    let mut want = Modifiers::default();
    let mut key = String::new();
    for ch in shortcut.chars() {
        match ch {
            '⌘' => want.platform = true,
            '⇧' => want.shift = true,
            '⌥' => want.alt = true,
            '⌃' => want.control = true,
            '↵' => key = "enter".into(),
            '⌫' => key = "backspace".into(),
            '⇥' => key = "tab".into(),
            other => key.push(other.to_ascii_lowercase()),
        }
    }
    keystroke.modifiers == want && keystroke.key == key
}

/// 全局可达的启动器：菜单栏、全局快捷键、设置窗口通过它驱动面板。
pub struct LauncherHandle {
    pub window: AnyWindowHandle,
    pub launcher: Entity<Launcher>,
}

impl Global for LauncherHandle {}

impl LauncherHandle {
    /// 在面板窗口上下文里操作启动器；面板窗口不存在时打印原因。
    pub fn update(
        cx: &mut App,
        f: impl FnOnce(&mut Launcher, &mut Window, &mut Context<Launcher>),
    ) {
        let Some(handle) = cx.try_global::<LauncherHandle>() else {
            eprintln!("helmp: 启动器还没创建");
            return;
        };
        let (window, launcher) = (handle.window, handle.launcher.clone());
        if let Err(err) = window.update(cx, |_, window, cx| {
            launcher.update(cx, |launcher, cx| f(launcher, window, cx))
        }) {
            eprintln!("helmp: 启动器窗口不可用：{err:#}");
        }
    }
}

// ======================= 渲染 =======================

/// 结果 id（`<provider>:<…>`，「最近使用」再带 `recent:` 前缀）所属的插件。
fn provider_of(id: &str) -> Option<&str> {
    let id = id.strip_prefix(RECENT_ID_PREFIX).unwrap_or(id);
    id.split_once(':').map(|(provider, _)| provider)
}

/// 应用搜索插件的 id：它的索引没建完时，搜索框提示「正在建立应用索引…」。
const APPS_PROVIDER: &str = "apps";

/// 根视图（不在任何范围里）搜索框的占位文字。Tab 进扩展由右侧的小键帽提示。
fn root_placeholder() -> &'static str {
    tr("搜索或输入命令", "Search or type a command")
}

/// 搜索框占位文字：范围里用范围自己的提示；首页在应用索引建好之前说明正在建索引
/// （此时搜不到应用是正常的，不说明的话用户会以为坏了）；之后有插件提供的寄语就显示寄语。
/// 占位文字本来就只在输入框为空时可见，打字后自然消失。
fn placeholder_for(
    scope_placeholder: Option<&str>,
    apps_indexed: bool,
    greeting: Option<&str>,
) -> String {
    match (scope_placeholder, greeting) {
        (Some(placeholder), _) => placeholder.to_string(),
        (None, _) if !apps_indexed => tr("正在建立应用索引…", "Indexing apps…").to_string(),
        (None, Some(greeting)) => greeting.to_string(),
        (None, None) => root_placeholder().to_string(),
    }
}

/// 列表里有几个小节标题：和 `render_list` 一样，分组名变了、且不为空才起一个新小节。
fn section_count(items: &[Item]) -> usize {
    let mut last: Option<&str> = None;
    let mut count = 0;
    for item in items {
        if last != Some(item.badge.as_str()) && !item.badge.is_empty() {
            count += 1;
        }
        last = Some(item.badge.as_str());
    }
    count
}

/// 根搜索列表本身（不封顶）有多高：上下内边距 + 小节标题 + 结果行。
fn compact_list_height(sections: usize, rows: usize) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let (sections, rows) = (sections as f32, rows as f32);
    COMPACT_LIST_TOP + sections * COMPACT_SECTION_HEIGHT + rows * COMPACT_ROW_HEIGHT + COMPACT_LIST_BOTTOM
}

/// ⌘K 菜单的高度：内边距 6×2、描边、标题行 28、每个动作 28（见 `render_actions_menu`）。
fn actions_menu_height(rows: usize) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let rows = rows as f32;
    12. + 2. + 28. + rows * 28.
}

/// 根搜索（精简形态）的面板高度（CARM-862）。
/// - 空输入：只有搜索栏 52；
/// - 刚打字、结果还没回来（`ready = false`）：先保持 `previous`，免得闪一下「没有结果」或先缩再长；
/// - 没有结果：多一行 44 的提示；
/// - 有结果：52 + 列表实际高度，520 封顶（超出后列表内部滚动）；
/// - ⌘K 菜单开着（`menu_rows`）：至少要放得下菜单。
fn compact_height(
    query_blank: bool,
    ready: bool,
    sections: usize,
    rows: usize,
    menu_rows: Option<usize>,
    previous: f32,
) -> f32 {
    let content = if query_blank {
        SEARCH_BAR_HEIGHT
    } else if !ready {
        previous
    } else if rows == 0 {
        SEARCH_BAR_HEIGHT + NO_RESULTS_HEIGHT
    } else {
        SEARCH_BAR_HEIGHT + compact_list_height(sections, rows)
    };
    let menu = menu_rows.map_or(0., |rows| {
        SEARCH_BAR_HEIGHT + actions_menu_height(rows) + COMPACT_MENU_BOTTOM * 2.
    });
    content.max(menu).clamp(SEARCH_BAR_HEIGHT, PANEL_MAX_HEIGHT)
}

fn kbd(text: impl Into<SharedString>, pal: &Palette, on_selection: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(5.))
        .rounded(px(5.))
        .bg(if on_selection {
            pal.selection_fg.opacity(0.22)
        } else {
            pal.key_bg
        })
        .text_color(if on_selection {
            pal.selection_fg
        } else {
            pal.key_fg
        })
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

fn chip(
    text: impl Into<SharedString>,
    tone: crate::provider::Tone,
    pal: &Palette,
    on_selection: bool,
) -> Div {
    let (bg, fg) = if on_selection {
        (pal.selection_fg.opacity(0.24), pal.selection_fg)
    } else {
        style::tone_colors(tone, pal.dark)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px(px(8.))
        .rounded(px(10.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(text.into())
}

pub fn icon_element(icon: &ItemIcon, size: Pixels, pal: &Palette) -> AnyElement {
    match icon {
        ItemIcon::None => div().flex_none().size(size).into_any_element(),
        ItemIcon::Image(path) => img(path.clone())
            .flex_none()
            .size(size)
            .rounded(size * 0.2)
            .into_any_element(),
        ItemIcon::File(path) => match crate::icons::png_for(path) {
            Some(png) => img(png).flex_none().size(size).into_any_element(),
            None => div()
                .flex_none()
                .size(size * 0.86)
                .m(size * 0.07)
                .rounded(size * 0.22)
                .bg(pal.key_bg)
                .into_any_element(),
        },
        ItemIcon::Symbol { name, tint } => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .rounded(size * 0.25)
            .bg(style::tint(*tint))
            .child(
                gpui_kit::component::Icon::empty()
                    .path(SharedString::from(format!("icons/{name}.svg")))
                    .text_color(gpui_kit::white())
                    .size(size * 0.58),
            )
            .into_any_element(),
        ItemIcon::Glyph(text) => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .text_size(size * 0.82)
            .line_height(size)
            .child(text.clone())
            .into_any_element(),
    }
}

fn brand_icon(size: Pixels) -> Img {
    static BYTES: &[u8] = include_bytes!("../resources/AppIcon-64.png");
    img(std::sync::Arc::new(Image::from_bytes(
        ImageFormat::Png,
        BYTES.to_vec(),
    )))
    .flex_none()
    .size(size)
}

/// 正在执行（输入即译的防抖 / 等模型）时详情区的加载占位：标题 + 几条骨架，而不是一片空白。
fn render_loading(item: &Item, pal: &Palette) -> Div {
    let bar = |width: f32| {
        Skeleton::new()
            .w(relative(width))
            .h(px(18.))
            .rounded(px(6.))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .flex_1()
        .min_w_0()
        .px(px(26.))
        .py(px(22.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(icon_element(&item.icon, px(40.), pal))
                .child(
                    div()
                        .text_size(px(15.))
                        .text_color(pal.muted)
                        .child(trf!("正在{}…", "{}…", item.action_title)),
                ),
        )
        .child(bar(0.92))
        .child(bar(0.78))
        .child(bar(0.55))
}

fn render_detail(
    detail: &Detail,
    pal: &Palette,
    result_text: Option<&Entity<TextareaState>>,
    item_id: &str,
    agent_info: Option<Div>,
) -> Div {
    let compact = agent_info.is_some();
    let image_with_paths = matches!(detail.blocks.as_slice(), [Block::Image(_), Block::Code(_)]);
    let mut pane = div()
        .flex()
        .flex_col()
        .gap(px(if compact { 8. } else { 16. }))
        .flex_1()
        .min_w_0()
        .px(px(if compact { 20. } else { 26. }))
        .pt(px(if compact { 12. } else { 22. }))
        .pb(px(if compact { 8. } else { 22. }))
        .overflow_hidden();
    if !detail.title.is_empty() || detail.icon != ItemIcon::None {
        let title = div()
            .text_size(px(if compact { 16. } else { 17. }))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(pal.fg)
            .child(detail.title.clone());
        let tag = detail
            .tag
            .as_ref()
            .map(|(tag, tone)| chip(tag.clone(), *tone, pal, false));
        let heading = if compact {
            let full_title = detail.title.clone();
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(
                    title
                        .id("agent-title")
                        .flex_1()
                        .min_w_0()
                        .line_height(px(19.))
                        .line_clamp(2)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full_title.clone())
                                .build(window, cx)
                        }),
                )
                .children(tag.map(|tag| tag.max_w(relative(0.45)).truncate()))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .min_w_0()
                .child(title)
                .children(tag.map(|tag| div().flex().child(tag)))
        };
        pane = pane.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(if compact { 8. } else { 12. }))
                .child(icon_element(&detail.icon, px(if compact { 28. } else { 40. }), pal))
                .child(heading),
        );
    }
    let has_result = detail
        .blocks
        .iter()
        .any(|block| matches!(block, Block::Result { .. }));
    for block in &detail.blocks {
        pane = pane.child(match block {
            Block::Text(text) => div()
                .text_size(px(15.))
                .line_height(px(24.))
                .text_color(pal.fg)
                .child(text.clone()),
            // 主结果用只读文本框：能用鼠标选中一部分复制，长文可滚动，换行原样保留。
            Block::Result { text, large } => {
                let (size, line) = if *large { (20., 30.) } else { (15., 23.) };
                let body = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(line * 3.))
                    .text_size(px(size))
                    .line_height(px(line))
                    .text_color(pal.fg);
                match result_text {
                    // 只读文本框自带 10 pt 的左右内边距：往外让出这么多，文字才和标题、说明左对齐。
                    Some(state) => body.mx(px(-10.)).child(
                        Textarea::new(state)
                            .appearance(false)
                            .readonly(true)
                            .h_full(),
                    ),
                    None => body.child(text.clone()),
                }
            }
            Block::Caption(text) => div()
                .text_size(px(12.))
                .text_color(pal.muted)
                .child(text.clone()),
            Block::Code(text) => div()
                .px(px(16.))
                .py(px(12.))
                .rounded(px(10.))
                .bg(pal.card)
                .font_family("Menlo")
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(pal.fg)
                .child(text.clone()),
            Block::Quote { label, text } => {
                let card = detail_card(label, pal, compact);
                let body = div()
                    .text_color(pal.fg)
                    .line_height(px(21.))
                    .child(text.clone());
                if compact {
                    card.min_h_0().child(
                        div()
                            .id(SharedString::from(format!("agent-question:{item_id}")))
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                } else {
                    card.child(body)
                }
            }
            Block::Markdown { label, text } => detail_card(label, pal, compact).min_h_0().child(
                div()
                    .id(SharedString::from(format!("markdown-preview:{item_id}")))
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_color(pal.fg)
                    .line_height(px(21.))
                    .child(
                        TextView::markdown("message", text.clone())
                            // 打开会话预览不应访问回复里引用的图片地址。
                            .image_source(|_| ImageSource::Custom(std::sync::Arc::new(|_, _| None)))
                            .on_link_click(|url, _, _, cx| {
                                if (url.starts_with("https://") || url.starts_with("http://"))
                                    && crate::effects::dry("open", url.as_ref()).is_none()
                                {
                                    cx.open_url(url);
                                }
                            }),
                    ),
            ),
            // 有可选中的结果文字时图只当参照，缩成矮条，把高度让给文字。
            Block::Image(path) => div()
                .flex()
                .flex_none()
                .justify_center()
                .rounded(px(12.))
                .bg(pal.control)
                .overflow_hidden()
                .child(
                    img(path.clone())
                        .max_h(px(if has_result {
                            96.
                        } else if image_with_paths {
                            180.
                        } else {
                            220.
                        }))
                        .max_w_full()
                        // 卡片的 overflow_hidden 只按矩形裁：铺满卡片的图（如色块）要自己圆角。
                        .rounded(px(12.))
                        .object_fit(ObjectFit::Contain),
                ),
        });
    }
    if let Some(info) = agent_info {
        pane = pane.child(info);
    } else if !detail.metadata.is_empty() {
        pane = pane.child(
            div()
                .flex_none()
                .mt_auto()
                .pt(px(14.))
                .border_t_1()
                .border_color(pal.separator)
                .child(metadata_grid(&detail.metadata, pal, px(8.))),
        );
    }
    if image_with_paths {
        // 路径很多时，仍能看到完整的路径列表和底部的元数据。
        div().flex_1().min_w_0().min_h_0().child(
            div()
                .id(SharedString::from(format!("file-image-detail:{item_id}")))
                .size_full()
                .overflow_y_scroll()
                .child(pane.flex_none()),
        )
    } else {
        pane
    }
}

fn metadata_grid(metadata: &[(String, String)], pal: &Palette, gap: Pixels) -> Div {
    // 固定标签列宽，值列可以折行显示完整路径。
    div().flex().flex_col().gap(gap).text_size(px(12.5)).children(
        metadata.iter().map(|(key, value)| {
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_color(pal.muted)
                        .child(key.clone()),
                )
                .child(div().flex_1().min_w_0().text_color(pal.fg).child(value.clone()))
        }),
    )
}

fn detail_card(label: &str, pal: &Palette, compact: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(14.))
        .py(px(if compact { 8. } else { 12. }))
        .rounded(px(10.))
        .bg(pal.card)
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(pal.muted)
                .child(label.to_owned()),
        )
}

impl Launcher {
    /// `plate`：选中底色由列表里那块共用的底板画（见 `render_list`），这一行自己不画。
    /// `lit`：底板此刻盖着这一行（没有底板时就是选中行），文字用选中色。
    fn render_row(
        &self,
        ix: usize,
        item: &Item,
        plate: bool,
        lit: bool,
        pal: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = ix == self.selected;
        // ⌘K 菜单开着时主色让给菜单里选中的那一项：这一行退成浅底、普通文字色，屏幕上只有一块主色。
        let on = lit && !self.actions_open;
        let compact = self.compact();
        let mut accessories = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .ml_auto()
            .pl(px(8.));
        // 根搜索没有底栏：选中行右侧直接写回车做什么、有操作时带 ⌘K。
        let hints = compact && selected;
        if hints {
            accessories = accessories
                .text_size(px(12.))
                .text_color(if on { pal.selection_muted } else { pal.muted });
            if self.running {
                accessories = accessories.child(tr("正在运行…", "Running…"));
            } else {
                let primary = if item.action_title.is_empty() {
                    tr("运行", "Run").to_string()
                } else {
                    item.action_title.clone()
                };
                // 动作名太长会把副标题挤成半截：只留键帽（见 `hint_shows_title`）。
                accessories = accessories.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(hint_shows_title(&primary), |hint| hint.child(primary))
                        .child(kbd("↵", pal, on)),
                );
                if !item.actions.is_empty() {
                    accessories = accessories.child(kbd("⌘K", pal, on));
                }
            }
        }
        for accessory in item.accessories.iter().filter(|_| !hints) {
            accessories = accessories.child(match accessory {
                Accessory::Text(text) => div()
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .text_color(if on { pal.selection_muted } else { pal.muted })
                    .child(text.clone())
                    .into_any_element(),
                Accessory::Tag { text, tone } => {
                    chip(text.clone(), *tone, pal, on).into_any_element()
                }
                Accessory::Keys(keys) => div()
                    .flex()
                    .gap(px(3.))
                    .children(keys.iter().map(|k| kbd(k.clone(), pal, on)))
                    .into_any_element(),
            });
        }
        let two_line = !item.subtitle.is_empty();
        div()
            .id(ElementId::Name(item.id.clone().into()))
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            // 根搜索：固定 40 一行（面板高度按行数算），副标题跟在标题后面。
            .when(compact, |row| row.h(px(COMPACT_ROW_HEIGHT)))
            .when(!compact, |row| row.min_h(px(if two_line { 48. } else { 44. })).py(px(4.)))
            // 结果列表是可滚动的纵向 flex：不禁止收缩的话，结果一多每行就被压扁到 min_h，
            // 行高和结果少时不一样，副标题也贴着下沿。
            .flex_none()
            .px(px(10.))
            .rounded(px(ROW_RADIUS))
            .text_color(if on { pal.selection_fg } else { pal.fg })
            // 底板还没接手的那一帧（列表刚换了一批）由这一行自己画，颜色和底板一样。
            .when(selected && !plate, |row| {
                row.bg(if on { pal.selection } else { pal.key_bg })
            })
            // 鼠标动过才显示悬停：只按键盘时，鼠标恰好停着的那一行不亮。
            .when(!selected && self.pointer_active, |row| {
                row.hover(|row| row.bg(pal.key_bg))
            })
            .when(
                self.scope_id() == Some(agents::SCOPE_ID)
                    && item
                        .completion
                        .as_ref()
                        .is_some_and(|completion| completion.unread),
                |row| {
                    row.child(
                        div()
                            .absolute()
                            .left(px(2.))
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .child(div().size(px(6.)).rounded_full().bg(if on {
                                pal.selection_fg
                            } else {
                                pal.accent
                            })),
                    )
                },
            )
            .child(match &item.icon {
                // 蓝色底块和选中行的底色几乎同色，选中时图标只剩一个白色符号、看不出底块：描一圈白边。
                ItemIcon::Symbol {
                    tint: crate::provider::Tint::Blue,
                    ..
                } if on => div()
                    .flex_none()
                    .rounded(px(7.))
                    .shadow(vec![BoxShadow {
                        color: gpui_kit::white().opacity(0.6),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.),
                        inset: false,
                    }])
                    .child(icon_element(&item.icon, px(if compact { 26. } else { 28. }), pal))
                    .into_any_element(),
                _ => icon_element(&item.icon, px(if compact { 26. } else { 28. }), pal),
            })
            .when(compact, |row| {
                row.child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(360.))
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.title.clone()),
                        )
                        .when(two_line, |line| {
                            line.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(if on { pal.selection_muted } else { pal.muted })
                                    .child(item.subtitle.clone()),
                            )
                        }),
                )
            })
            .when(!compact, |row| row.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.title.clone()),
                    )
                    .when(two_line, |col| {
                        col.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(if on { pal.selection_muted } else { pal.muted })
                                .child(item.subtitle.clone()),
                        )
                    }),
            ))
            .child(accessories)
            // 剪贴板条目双击先在面板里按 ⌘C，其他条目双击执行主操作。
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.selected = ix;
                this.result = None;
                cx.notify();
                if event.click_count() >= 2 {
                    this.double_click_selected(window, cx);
                }
            }))
            .into_any_element()
    }

    fn render_list(&mut self, pal: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let compact = self.compact();
        if self.entering || self.items.is_empty() {
            self.list_key = None;
            self.plate = None;
        }
        if self.entering {
            // 刚进入 / 退出范围：眼前还是上一处的列表，新内容回来前先空着（随后淡入）。
            return div().flex_1().into_any_element();
        }
        if compact && self.items.is_empty() {
            // 根搜索：空输入、或刚打字结果还没回来时下面什么都不显示；查完确实没有才提示一行。
            if self.query.trim().is_empty() || self.items_query != self.query {
                return div().into_any_element();
            }
            return div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(NO_RESULTS_HEIGHT))
                .px(px(20.))
                .text_size(px(13.))
                .text_color(pal.muted)
                .child(tr(
                    "没有结果 · 按 Tab 可在扩展里继续",
                    "No results · Press Tab to continue in an extension",
                ))
                .into_any_element();
        }
        if self.items.is_empty() {
            // 范围里的空状态：说清是「这里本来就没东西」还是「这个词没搜到」。
            // 需要用户去做点什么的（没配模型、功能被关了）由扩展自己给一条带回车动作的结果。
            let query = self.query.trim();
            let text = if query.is_empty() && self.scope.is_none() {
                tr("输入以搜索", "Type to search").to_string()
            } else if query.is_empty() {
                tr("这里还没有内容", "Nothing here yet").to_string()
            } else {
                trf!("没有匹配「{}」的结果", "No results for “{}”", query)
            };
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(20.))
                .text_color(pal.muted)
                .child(div().max_w_full().truncate().child(text))
                .into_any_element();
        }
        // 选中底板：整个列表只有一块，跟着选中项走。行的位置用上一帧量出来的（列表结构没变才作数）。
        let key = list_layout_key(compact, &self.items);
        let measured = self.list_key.replace(key) == Some(key);
        let plate_bounds = measured
            .then(|| {
                let child = *self.row_children.get(self.selected)?;
                let row = self.scroll.bounds_for_item(child)?;
                (row.size.height > px(0.)).then(|| (row.origin.y - self.scroll.bounds().origin.y, row.size.height))
            })
            .flatten();
        // 底板此刻的位置：朝选中行走一步（见 `motion::step_selection`）。结构刚变的那一帧没有底板，
        // 选中行自己画底色；排完版后再画一帧，底板直接落在选中行上接手。
        let plate_at = match plate_bounds {
            Some((top, height)) => {
                let dt = self.plate_tick.take().map_or(0., |tick| tick.elapsed().as_secs_f32());
                let (spring, settled) = crate::motion::step_selection(
                    self.plate,
                    f32::from(top),
                    dt,
                    crate::motion::enabled(),
                );
                self.plate = Some(spring);
                if !settled {
                    self.plate_tick = Some(Instant::now());
                    window.request_animation_frame();
                }
                Some((px(spring.position), height))
            }
            None => {
                self.plate = None;
                self.plate_tick = None;
                if !measured {
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
                None
            }
        };
        let plate = match plate_at {
            Some((top, height)) => div()
                .absolute()
                .left(px(LIST_PAD_X))
                .right(px(LIST_PAD_X))
                .top(top)
                .h(height)
                .rounded(px(ROW_RADIUS))
                .bg(if self.actions_open { pal.key_bg } else { pal.selection })
                .into_any_element(),
            // 占位：保持「第 0 个子元素是底板」，行的下标不随底板有无变化。
            None => div()
                .absolute()
                .left(px(LIST_PAD_X))
                .top(px(LIST_PAD_Y))
                .size_0()
                .into_any_element(),
        };
        let list_top = self.scroll.bounds().origin.y;
        let has_plate = plate_at.is_some();
        let mut children: Vec<AnyElement> = vec![plate];
        let mut row_children = vec![0; self.items.len()];
        let mut last_badge: Option<&str> = None;
        let items: Vec<(usize, Item)> = self.items.iter().cloned().enumerate().collect();
        let has_unread = self.scope_id() == Some(agents::SCOPE_ID)
            && self.items.iter().any(|item| {
                item.completion.as_ref().is_some_and(|completion| completion.unread)
            });
        let mut i = 0;
        while i < items.len() {
            let (ix, item) = &items[i];
            if last_badge != Some(item.badge.as_str()) && !item.badge.is_empty() {
                children.push(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .px(px(12.))
                        .when(compact, |heading| heading.h(px(COMPACT_SECTION_HEIGHT)))
                        .when(!compact, |heading| heading.pt(px(10.)).pb(px(4.)))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pal.muted)
                        .child(if self.scope.is_some() {
                            // 范围内（如 Agent 会话）的小节标题带数量：「等你处理 · 2」。
                            let count = self.items.iter().filter(|i| i.badge == item.badge).count();
                            format!("{} · {count}", item.badge)
                        } else {
                            item.badge.clone()
                        })
                        .when(has_unread && item.completion.is_some(), |heading| {
                            heading.child(
                                div()
                                    .id("mark-completed-read")
                                    .px(px(6.))
                                    .rounded(px(4.))
                                    .text_size(px(11.))
                                    .text_color(pal.accent)
                                    .cursor_pointer()
                                    .hover(|button| button.bg(pal.key_bg))
                                    .tooltip(|window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tr(
                                            "将当前列表中的完成会话标为已读",
                                            "Mark completed sessions in this list as read",
                                        ))
                                        .build(window, cx)
                                    })
                                    .child(tr("全部标为已读", "Mark All Read"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mark_list_read(cx);
                                    })),
                            )
                        })
                        .into_any_element(),
                );
            }
            last_badge = Some(item.badge.as_str());
            let child = children.len();
            row_children[*ix] = child;
            // 文字跟着底板走：底板盖住大半的那一行用选中的文字色。要是按「选中项」立刻换色，
            // 底板滑到之前新选中行的白字会落在浅色面板上，看不见。
            let lit = match plate_at {
                Some((top, height)) => self.scroll.bounds_for_item(child).is_some_and(|row| {
                    plate_covers(
                        f32::from(top),
                        f32::from(height),
                        f32::from(row.origin.y - list_top),
                        f32::from(row.size.height),
                    )
                }),
                None => *ix == self.selected,
            };
            children.push(self.render_row(*ix, item, has_plate, lit, pal, cx));
            i += 1;
        }
        self.row_children = row_children;
        let list = div()
            .id("results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(LIST_PAD_X))
            .when(compact, |list| {
                list.pt(px(COMPACT_LIST_TOP)).pb(px(COMPACT_LIST_BOTTOM))
            })
            .when(!compact, |list| list.py(px(LIST_PAD_Y)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if !this.pointer_active {
                    this.pointer_active = true;
                    cx.notify();
                }
            }))
            .children(children);
        let overflows = compact
            && SEARCH_BAR_HEIGHT
                + compact_list_height(section_count(&self.items), self.items.len())
                > PANEL_MAX_HEIGHT;
        if !overflows {
            return list.into_any_element();
        }
        // 根搜索到 520 封顶后列表在里面滚动：底部渐隐，提示下面还有。
        // 渐隐到接近不透明的面板底色：半透明的面板色压在文字上只能淡化一半，看不出「下面还有」。
        let fade = |a: f32| Hsla { a: a * 0.92, ..pal.panel };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(COMPACT_FADE))
                    // 渐隐层几乎不透明，不跟面板一样裁圆角的话，面板下面两个角会露出直角。
                    .rounded_b(px(crate::panel::CORNER_RADIUS as f32))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(fade(0.), 0.),
                        linear_color_stop(fade(1.), 1.),
                    )),
            )
            .into_any_element()
    }

    fn current_detail(&self) -> Option<Detail> {
        let item = self.selected_item();
        if let Some(result) = &self.result
            && item.is_none_or(|item| item.id == result.item_id)
        {
            return Some(result.detail.clone());
        }
        let item = item?;
        Some(item.detail.clone().unwrap_or_else(|| Detail {
            icon: item.icon.clone(),
            title: item.title.clone(),
            blocks: if item.subtitle.is_empty() {
                Vec::new()
            } else {
                vec![Block::Text(item.subtitle.clone())]
            },
            ..Detail::default()
        }))
    }

    /// 详情区：加载中显示占位，否则显示当前详情（主结果文字放进可选中的只读文本框）。
    fn render_current_detail(
        &mut self,
        pal: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.loading() {
            return self.selected_item().map(|item| render_loading(item, pal));
        }
        let detail = self.current_detail()?;
        let text = detail.blocks.iter().find_map(|block| match block {
            Block::Result { text, .. } => Some(text.clone()),
            _ => None,
        });
        let state = text.map(|text| self.result_text_state(text, window, cx));
        let agent_id = self
            .selected_item()
            .filter(|item| {
                provider_of(&item.id) == Some(agents::SCOPE_ID)
                    && item.detail.is_some()
                    && self.result.as_ref().is_none_or(|result| item.id != result.item_id)
            })
            .map(|item| item.id.clone());
        if self.expanded_agent_info != agent_id {
            self.expanded_agent_info = None;
        }
        let agent_info = agent_id.map(|id| self.render_agent_info(&detail, id, pal, cx));
        let item_id = self.selected_item().map_or("", |item| item.id.as_str());
        Some(render_detail(&detail, pal, state.as_ref(), item_id, agent_info))
    }

    fn render_agent_info(
        &self,
        detail: &Detail,
        id: String,
        pal: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        use gpui_kit::component::{Icon, IconName};

        let expanded = self.expanded_agent_info.as_ref() == Some(&id);
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronUp
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .mt_auto()
            .pt(px(3.))
            .border_t_1()
            .border_color(pal.separator)
            .when(expanded, |footer| {
                footer.child(
                    div()
                        .id("agent-info-fields")
                        .max_h(px(104.))
                        .overflow_y_scroll()
                        .px(px(4.))
                        .py(px(3.))
                        .child(metadata_grid(&detail.metadata, pal, px(4.))),
                )
            })
            .child(
                div()
                    .id("agent-info-toggle")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(24.))
                    .px(px(4.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .text_color(pal.muted)
                    .cursor_pointer()
                    .hover(|row| row.bg(pal.key_bg).text_color(pal.fg))
                    .child(Icon::new(chevron).text_color(pal.muted).size(px(12.)))
                    .child(tr("会话信息", "Session Info"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.expanded_agent_info = (this.expanded_agent_info.as_ref() != Some(&id))
                            .then(|| id.clone());
                        cx.notify();
                    })),
            )
    }

    /// 主结果文字的只读文本框；文字变了才重建（保留用户的选区）。
    fn result_text_state(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some((cached, state)) = &self.result_text
            && *cached == text
        {
            return state.clone();
        }
        let value = text.clone();
        let state = cx.new(|cx| {
            let mut area = TextareaState::new(window, cx);
            area.set_value(value, window, cx);
            area
        });
        self.result_text = Some((text, state.clone()));
        state
    }

    fn render_form(&mut self, pal: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.form else {
            return div().into_any_element();
        };
        let control_width = SIDE_WIDTH - FORM_SIDE_PADDING * 2. - px(1.);
        let mut pane = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w(SIDE_WIDTH)
            .flex_none()
            .px(FORM_SIDE_PADDING)
            .py(px(18.))
            .border_r_1()
            .border_color(pal.separator);
        for (fx, (field, state)) in form.form.fields.iter().zip(&form.states).enumerate() {
            let label = div()
                .text_size(px(12.))
                .text_color(pal.muted)
                .child(field.label.clone());
            let control = match state {
                FieldState::Line(input) => div()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(9.))
                    .bg(pal.card)
                    .child(Input::new(input).appearance(false))
                    .into_any_element(),
                FieldState::Area(area) => div()
                    .flex_1()
                    .min_h(px(120.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(pal.card)
                    .child(Textarea::new(area).appearance(false).h_full())
                    .into_any_element(),
                FieldState::Select(selected) => {
                    let FieldKind::Select { options } = &field.kind else {
                        unreachable!("select state must belong to a select field");
                    };
                    let selected = *selected;
                    let current = options
                        .get(selected)
                        .map(|(label, _)| label.clone())
                        .unwrap_or_default();
                    let item_id = form.item_id.clone();
                    let labels: Vec<SharedString> =
                        options.iter().map(|(label, _)| label.clone().into()).collect();
                    // 多行输入框会撑满剩余高度，请把后面的菜单朝上展开。
                    let anchor = if form.states[..fx]
                        .iter()
                        .any(|state| matches!(state, FieldState::Area(_)))
                    {
                        Anchor::BottomLeft
                    } else {
                        Anchor::TopLeft
                    };
                    let id = ElementId::NamedInteger(
                        format!("form-{item_id}-field-{fx}").into(),
                        self.form_menu_generation,
                    );
                    let button = Button::new(id.clone())
                        .small()
                        .label(current)
                        .accessibility_label(field.label.clone())
                        .dropdown_caret(true)
                        .w_full()
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .bg(pal.control)
                        .border_1()
                        .border_color(pal.separator)
                        .shadow_none()
                        .text_color(pal.fg);
                    if labels.is_empty() {
                        button.disabled(true).into_any_element()
                    } else {
                        let pal = *pal;
                        let choose = Rc::new(cx.listener(move |this, index: &IndexPath, window, cx| {
                            if let Some(form) = &mut this.form
                                && form.item_id == item_id
                                && let Some(FieldState::Select(value)) = form.states.get_mut(fx)
                                && *value != index.row
                            {
                                *value = index.row;
                                this.schedule_auto_run(window, cx);
                                cx.notify();
                            }
                        }));
                        Popover::new(id)
                            .w(control_width)
                            .anchor(anchor)
                            .offset(px(4.))
                            .trigger(button)
                            .content(move |_, window, cx| {
                                let popover = cx.weak_entity();
                                let list = window.use_keyed_state(
                                    ("form-choices", cx.entity_id()),
                                    cx,
                                    |window, cx| {
                                        let choose = choose.clone();
                                        window
                                            .subscribe(&cx.entity(), cx, move |_, event, window, cx| {
                                                if let ListEvent::Confirm(index) = event {
                                                    let _ = popover.update(cx, |state, cx| {
                                                        state.dismiss(window, cx)
                                                    });
                                                    choose(index, window, cx);
                                                }
                                            })
                                            .detach();
                                        let list = ListState::new(
                                            FormChoices {
                                                labels: labels.clone(),
                                                selected,
                                                color: pal.fg,
                                            },
                                            window,
                                            cx,
                                        );
                                        list.focus_handle(cx).focus(window, cx);
                                        list
                                    },
                                );
                                div()
                                    .w(control_width)
                                    .rounded(px(7.))
                                    .bg(pal.control)
                                    .border_1()
                                    .border_color(pal.separator)
                                    .overflow_hidden()
                                    .child(List::new(&list).p(px(4.)).max_h(px(268.)))
                            })
                            .into_any_element()
                    }
                }
            };
            let grow = matches!(state, FieldState::Area(_));
            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .when(grow, |field| field.flex_1())
                    .child(label)
                    .child(control),
            );
        }
        pane.into_any_element()
    }

    fn render_actions_menu(&self, pal: &Palette) -> AnyElement {
        let Some(item) = self.selected_item() else {
            return div().into_any_element();
        };
        let mut menu = div()
            .absolute()
            .right(px(10.))
            // 根搜索没有底栏，菜单贴着面板下沿；面板高度会为它让出空间（见 `compact_height`）。
            .bottom(px(if self.compact() { COMPACT_MENU_BOTTOM } else { 46. }))
            .w(px(260.))
            .p(px(6.))
            .rounded(px(MENU_RADIUS))
            // 不透明：菜单没有自己的模糊层，底色带一点透明的话，深色下会透出底下那几行的字。
            .bg(Hsla { a: 1., ..pal.window })
            .border_1()
            .border_color(pal.separator)
            .shadow_lg()
            .child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.muted)
                    .truncate()
                    .child(item.title.clone()),
            );
        for (ix, action) in self.menu_actions().into_iter().enumerate() {
            let on = ix == self.action_selected;
            menu = menu.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(MENU_ROW_RADIUS))
                    .when(on, |row| row.bg(pal.selection).text_color(pal.selection_fg))
                    .when(!on, |row| row.text_color(pal.fg))
                    .child(action.title.clone())
                    .when_some(action.shortcut.clone(), |row, shortcut| {
                        row.child(
                            div()
                                .ml_auto()
                                .text_size(px(12.))
                                .text_color(if on { pal.selection_muted } else { pal.muted })
                                .child(shortcut),
                        )
                    }),
            );
        }
        menu.into_any_element()
    }

    fn render_search_bar(&self, pal: &Palette, cx: &mut Context<Self>) -> AnyElement {
        // 图标和字号 22（设计稿方向 A），进了范围也不变：搜索框是同一个对象，进出范围时字不该跳一下大小。
        // 分隔线只在下面有内容时出现。
        let root = self.scope.is_none();
        let text_size = px(22.);
        let separated = !self.compact() || self.panel_height > SEARCH_BAR_HEIGHT;
        let mut bar = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(SEARCH_BAR_HEIGHT))
            .px(px(20.))
            // 分隔线一直占着 1px（不显示时透明）：否则它出现时搜索栏里内容上移半个像素，打字时搜索栏跟着跳。
            .border_b_1()
            .border_color(if separated { pal.separator } else { transparent_black() })
            .children(theme_banner(pal))
            .child(
                gpui_kit::component::Icon::empty()
                    .path("icons/search.svg")
                    .text_color(pal.muted)
                    .size(text_size),
            );
        if let Some(active) = &self.scope {
            let (bg, fg) = style::scope_colors(active.scope.tint, pal.dark);
            let label = div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.))
                .px(px(10.))
                .rounded(px(7.))
                .bg(bg)
                .text_color(fg)
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(active.scope.label.clone());
            // 标签从搜索图标右边展开、把输入的字推开，和面板变宽是同一拍；减少动态效果时直接出现。
            bar = bar.child(if crate::motion::enabled() && self.scope_entered_live {
                div()
                    .flex()
                    .flex_none()
                    .overflow_hidden()
                    .child(label)
                    .with_animation(
                        SharedString::from(format!("scope-label-{}", active.scope.id)),
                        Animation::new(crate::motion::BASE).with_easing(ease_out_quint()),
                        |wrap, t| wrap.max_w(px(SCOPE_LABEL_MAX * t)).opacity(t),
                    )
                    .into_any_element()
            } else {
                label.into_any_element()
            });
        }
        bar = bar.child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text_size)
                // 输入框自带 10px 左内边距，加上 gap 12 图标离字太远；去掉后间距就是 gap。
                .child(Input::new(&self.input).appearance(false).pl_0()),
        );
        if root && self.input.read(cx).value().is_empty() {
            // 空的根搜索只剩一行：用小键帽提示 Tab 能进扩展（占位文字里不再写这句）。
            bar = bar.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(22.))
                    .px(px(7.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(pal.separator)
                    .text_size(px(11.))
                    .text_color(pal.muted)
                    .child(tr("Tab 扩展", "Tab Extensions")),
            );
        }
        if let Some(active) = &self.scope
            && active.scope.filters.len() > 1
        {
            let mut seg = div()
                .flex()
                .p(px(2.))
                .rounded(px(8.))
                .bg(pal.key_bg)
                .text_size(px(12.));
            for (fx, name) in active.scope.filters.iter().enumerate() {
                let on = fx == active.filter;
                seg = seg.child(
                    div()
                        .id(SharedString::from(format!("filter-{fx}")))
                        .h(px(24.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .when(on, |b| {
                            b.bg(pal.control)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.fg)
                                .shadow_sm()
                        })
                        .when(!on, |b| b.text_color(pal.key_fg))
                        .child(name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(active) = &mut this.scope {
                                active.filter = fx;
                                this.selected = 0;
                                this.refresh(cx);
                            }
                        })),
                );
            }
            bar = bar.child(seg);
        }
        bar.into_any_element()
    }

    fn render_footer(&self, pal: &Palette) -> AnyElement {
        let mut context = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(brand_icon(px(16.)).rounded(px(4.)))
            .child("Helmp");
        if let Some(active) = &self.scope {
            context = context.child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(pal.muted)
                    .child(format!("› {}", active.scope.label)),
            );
        }
        let hint = |label: SharedString, key: SharedString| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(label)
                .child(kbd(key, pal, false))
        };
        let mut footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .h(px(40.))
            .pl(px(16.))
            .pr(px(14.))
            .border_t_1()
            .border_color(pal.separator)
            .text_size(px(12.))
            .text_color(pal.key_fg)
            .child(context);
        let mut right = div().ml_auto().flex().items_center().gap(px(16.));
        if self.running {
            right = right.child(div().text_color(pal.muted).child(tr("正在运行…", "Running…")));
        } else if let Some(item) = self.selected_item() {
            let primary = match self.result_actions().and_then(|actions| actions.first()) {
                Some(action) => action.title.clone(),
                // 表单也用结果自己的动作名（保存、提交、翻译），比笼统的「运行」说得清回车会做什么。
                None if item.action_title.is_empty() => tr("运行", "Run").to_string(),
                None => item.action_title.clone(),
            };
            right = right.child(hint(primary.into(), "↵".into()));
            if !item.actions.is_empty() || self.result_actions().is_some() {
                right = right.child(hint(tr("操作", "Actions").into(), "⌘K".into()));
            }
        }
        // Helmp 设置不进搜索结果（容易和系统设置混淆），入口提示常驻在右下角。
        right = right.child(hint(tr("设置", "Settings").into(), "⌘,".into()));
        footer = footer.child(right);
        footer.into_any_element()
    }
}

/// 插件主题的背景图：只铺在搜索栏里（下沿正好是分隔线，列表文字始终落在纯色底上），
/// 上面压一层底色，从 `IMAGE_SCRIM` 往下加深，占位文字靠它保持清楚（校验按 `IMAGE_SCRIM` 估算）。
fn theme_banner(pal: &Palette) -> Option<AnyElement> {
    use crate::providers::plugins::theme;
    let active = theme::current()?;
    let path = active.theme.image(pal.dark)?.clone();
    #[allow(clippy::cast_possible_truncation)]
    let scrim = theme::IMAGE_SCRIM as f32;
    let tint = |a: f32| Hsla { a, ..pal.panel };
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden()
            .child(img(path).size_full().object_fit(ObjectFit::Cover))
            .child(div().absolute().top_0().left_0().size_full().bg(linear_gradient(
                180.,
                linear_color_stop(tint(scrim), 0.),
                linear_color_stop(tint(scrim + 0.25), 1.),
            )))
            .into_any_element(),
    )
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 输入框等 GPUI Kit 组件跟随明暗（只在模式真的变化时切换全局主题）。
        crate::settings::sync_component_theme(window, cx);
        self.sync_form(window, cx);
        self.sync_completion_view();
        let pal = style::palette(window);
        let layout = self.layout();
        self.sync_panel_size(window, cx);

        let body = match layout {
            Layout::List => {
                self.expanded_agent_info = None;
                self.render_list(&pal, window, cx)
            }
            Layout::Split => {
                let list = self.render_list(&pal, window, cx);
                let detail = self.render_current_detail(&pal, window, cx);
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(SIDE_WIDTH)
                            .flex_none()
                            .border_r_1()
                            .border_color(pal.separator)
                            .child(list),
                    )
                    .children(detail)
                    .into_any_element()
            }
            Layout::Form => {
                let form = self.render_form(&pal, cx);
                let detail = self.render_current_detail(&pal, window, cx);
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(form)
                    .children(detail)
                    .into_any_element()
            }
        };

        // 进出范围后新内容晚一拍淡入（容器先动）；根搜索里打字时结果直接出现，不淡入。
        // 范围里一直包着这一层（只是不淡入时恒为不透明）：包不包来回切的话，里面的元素状态会跟着重置。
        let body = if self.compact() {
            body
        } else {
            let fade = self.content_fade && crate::motion::enabled();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(body)
                .with_animation(
                    ElementId::NamedInteger("scope-content".into(), self.content_generation),
                    Animation::new(crate::motion::BASE),
                    move |body, t| {
                        body.opacity(if fade {
                            crate::motion::delayed(t, CONTENT_FADE_DELAY)
                        } else {
                            1.
                        })
                    },
                )
                .into_any_element()
        };
        self.settled = self.visible;

        div()
            .id("launcher")
            .relative()
            .capture_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .size_full()
            .rounded(px(crate::panel::CORNER_RADIUS as f32))
            .bg(pal.panel)
            .text_color(pal.fg)
            .text_size(px(13.))
            .overflow_hidden()
            .child(self.render_search_bar(&pal, cx))
            .child(body)
            // 根搜索不显示底栏（设计稿方向 A）；扩展里保留。
            .when(!self.compact(), |root| root.child(self.render_footer(&pal)))
            .when(self.actions_open, |root| {
                root.child(self.render_actions_menu(&pal))
            })
    }
}

#[cfg(test)]
mod tests {
    // 不用 `super::*`：那会把 gpui 的 `test` 宏一起导进来，盖掉标准 `#[test]`。
    use std::time::Duration;

    use super::{
        Deactivated, Escape, RESHOW_GRACE, ViewedCompletions, end_position, on_deactivated,
        on_escape, placeholder_for, provider_of, selection_after_refresh, should_reset,
        compact_height, section_count, NO_RESULTS_HEIGHT, PANEL_MAX_HEIGHT, SEARCH_BAR_HEIGHT,
        FormRuns, Resize, hint_shows_title, is_new_list, keep_section_order, list_layout_key,
        plate_covers, resize_transition,
    };
    use crate::provider::Item;

    const LIMIT: Duration = Duration::from_secs(90);

    fn item(id: &str, pinned_to_top: bool) -> Item {
        Item {
            id: id.into(),
            pinned_to_top,
            ..Item::blank()
        }
    }

    #[test]
    fn entering_the_clipboard_selects_the_latest_clip_not_a_pinned_one() {
        // 唤起剪贴板多半是要贴刚复制的东西：置顶记录排在最前，但默认选中的必须是最近一条，
        // 否则回车（或双击）贴出去的是很久以前置顶的那条。
        let items = [
            item("clipboard:7", true),
            item("clipboard:3", true),
            item("clipboard:9", false),
            item("clipboard:8", false),
        ];
        assert_eq!(selection_after_refresh(&items, None, true), 2);
        // 进入前选中的恰好是置顶那条（面板上次停在剪贴板里）也不保留：进入就回到默认项。
        assert_eq!(selection_after_refresh(&items, Some("clipboard:7"), true), 2);
        // 已经在列表里、后台刷新：保持用户自己选的那条，哪怕它是置顶的。
        assert_eq!(selection_after_refresh(&items, Some("clipboard:7"), false), 0);
        assert_eq!(selection_after_refresh(&items, Some("clipboard:8"), false), 3);
        // 原来那条没了：同样落到最近一条，而不是置顶的。
        assert_eq!(selection_after_refresh(&items, Some("gone"), false), 2);
        // 全是置顶 / 没有置顶 / 空列表：退回第一条。
        let all_pinned = [item("clipboard:1", true), item("clipboard:2", true)];
        assert_eq!(selection_after_refresh(&all_pinned, None, true), 0);
        let plain = [item("apps:a", false), item("apps:b", false)];
        assert_eq!(selection_after_refresh(&plain, None, true), 0);
        assert_eq!(selection_after_refresh(&[], None, true), 0);
    }

    #[test]
    fn scrolling_past_unread_sessions_commits_read_only_when_the_panel_hides() {
        // 用旋钮在 Agent 列表里滚过未读会话时不能写回执：写了列表就按已读重排，选中项跳走、没法往下翻。
        let turn = |id: &str, revision: &str| Some((id.to_string(), revision.to_string()));
        let mut viewed = ViewedCompletions::default();
        viewed.show(turn("a", "done:1"));
        viewed.show(turn("b", "done:4"));
        viewed.show(None); // 滚到一条没有未读详情的会话
        viewed.show(turn("c", "done:2"));
        viewed.show(turn("c", "done:3")); // 停在同一会话时它又完成了一轮：只算最新那轮
        assert!(viewed.pending.keys().eq(["a", "b"]), "离开的会话只记下来，等收起面板");
        // 收起面板：看过的全部一次交出（含正停在详情里的 c），没滚到的会话仍是未读。
        let committed = viewed.finish();
        let expected = [("a", "done:1"), ("b", "done:4"), ("c", "done:3")]
            .map(|(id, revision)| (id.to_string(), revision.to_string()));
        assert!(committed.into_iter().eq(expected));
        // 提交过就清空：下次打开面板不会重复提交上一轮的记录。
        assert!(viewed.finish().is_empty());
    }

    #[test]
    fn escape_in_the_clipboard_closes_the_panel_instead_of_going_back() {
        // 用户要求：剪贴板里按 Esc 直接关掉，不退回主搜索（输入了筛选词也一样）。
        assert_eq!(on_escape(false, Some("clipboard"), false), Escape::Hide);
        // 其他范围不变：Esc 仍是「返回」（插件命令的表单靠它回到主搜索）。
        assert_eq!(on_escape(false, Some("translate"), false), Escape::ExitScope);
        assert_eq!(
            on_escape(false, Some("plugins:dev.helmp.flomo/memo"), false),
            Escape::ExitScope
        );
        assert_eq!(on_escape(false, None, false), Escape::Hide);
        // 有结果（出错说明等）盖在列表上时，先关掉结果，哪里都不去。
        assert_eq!(on_escape(true, Some("clipboard"), false), Escape::DismissResult);
        assert_eq!(on_escape(true, None, false), Escape::DismissResult);
    }

    #[test]
    fn cursor_end_counts_lines_and_utf16_columns() {
        // ↑ 调出历史后光标要落在文末：列按 UTF-16 算错一位，中文或 emoji 后接着打的字就会插进中间。
        let end = end_position("第一行\nhi 👋");
        assert_eq!((end.line, end.character), (1, 5));
        let end = end_position("");
        assert_eq!((end.line, end.character), (0, 0));
        let end = end_position("末尾换行\n");
        assert_eq!((end.line, end.character), (1, 0));
    }

    #[test]
    fn result_reshown_after_a_background_action_survives_a_focus_bounce() {
        // 截图、权限检查这类动作执行时面板是收起的，焦点可能在别的进程手里；面板弹出展示结果后，
        // 系统才把前台还给原来的 App。这时若照常收起，结果一闪而过（用户报告「截图没反应」的根因）。
        let just = Some(Duration::from_millis(200));
        assert_eq!(on_deactivated(true, false, just), Deactivated::Reclaim);
        // 过了这段时间再失去焦点：用户自己点到了别处，照常收起。
        assert_eq!(on_deactivated(true, false, Some(RESHOW_GRACE)), Deactivated::Hide);
        // 普通唤起（不是为结果弹出）失去焦点：收起。
        assert_eq!(on_deactivated(true, false, None), Deactivated::Hide);
        // 焦点已经回来，或面板本来就收起了：什么也不做。
        assert_eq!(on_deactivated(true, true, just), Deactivated::Ignore);
        assert_eq!(on_deactivated(false, false, just), Deactivated::Ignore);
    }

    #[test]
    fn keeps_query_when_reopened_quickly() {
        // 刚关掉又唤起，多半是想接着改上次的搜索，清掉会逼用户重打。
        assert!(!should_reset(Some(Duration::from_secs(5)), LIMIT, false));
    }

    #[test]
    fn clears_query_after_reset_window() {
        // 隔了一段时间再唤起是新意图，残留旧词会让第一屏结果全是无关内容。
        assert!(should_reset(Some(Duration::from_secs(90)), LIMIT, false));
        assert!(should_reset(Some(Duration::from_secs(600)), LIMIT, false));
    }

    #[test]
    fn clears_query_after_executing_a_result() {
        // 打开了微信就算任务完成，下次唤起不应还停在「wx」上。
        assert!(should_reset(Some(Duration::from_secs(1)), LIMIT, true));
    }

    #[test]
    fn zero_limit_always_clears() {
        // HELMP_RESET_AFTER_SECS=0 的语义是「每次都是新的」。
        assert!(should_reset(Some(Duration::ZERO), Duration::ZERO, false));
    }

    #[test]
    fn first_show_has_nothing_to_clear() {
        assert!(!should_reset(None, LIMIT, false));
    }

    #[test]
    fn placeholder_explains_the_current_state() {
        // 刚启动时搜不到应用是因为索引还没建完：不说明，用户会以为坏了。
        assert_eq!(placeholder_for(None, false, None), "正在建立应用索引…");
        // 根搜索只剩一行（CARM-862）：占位文字短到一眼看完；Tab 进扩展改由右侧的小键帽提示。
        assert_eq!(placeholder_for(None, true, None), "搜索或输入命令");
        // 进入范围后提示这个范围能做什么，与索引状态无关。
        assert_eq!(
            placeholder_for(Some("输入要翻译的文字"), false, None),
            "输入要翻译的文字"
        );
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(placeholder_for(None, false, None), "Indexing apps…");
            assert_eq!(placeholder_for(None, true, None), "Search or type a command");
        });
    }

    #[test]
    fn plugin_greetings_only_replace_the_home_placeholder() {
        // 寄语只在全局搜索里代替首页提示；范围自己的提示、索引中的说明都比寄语重要。
        let greeting = Some("Well begun is half done.");
        assert_eq!(
            placeholder_for(None, true, greeting),
            "Well begun is half done."
        );
        assert_eq!(
            placeholder_for(Some("输入要翻译的文字"), true, greeting),
            "输入要翻译的文字"
        );
        assert_eq!(placeholder_for(None, false, greeting), "正在建立应用索引…");
    }

    #[test]
    fn root_search_is_one_line_until_there_is_something_to_show() {
        // CARM-862：唤起时只有一行搜索栏，不再摆首页推荐；有了结果才往下长。
        let h = |blank, ready, sections, rows| compact_height(blank, ready, sections, rows, None, 200.);
        assert_eq!(h(true, true, 0, 0), SEARCH_BAR_HEIGHT);
        // 删空：收回一行，哪怕上一批结果还在列表里。
        assert_eq!(h(true, true, 2, 5), SEARCH_BAR_HEIGHT);
        // 刚打字、结果还没回来：保持原高度，不先闪「没有结果」再长回去。
        assert_eq!(h(false, false, 0, 0), 200.);
        // 查完确实没有：只多一行提示。
        assert_eq!(h(false, true, 0, 0), SEARCH_BAR_HEIGHT + NO_RESULTS_HEIGHT);
    }

    #[test]
    fn root_search_height_follows_the_rows_and_caps_at_520() {
        // 设计稿「少量结果」：最佳匹配 1 行 + 应用 2 行 = 52 + 4 + 2×24 + 3×40 + 8 = 232。
        // 算错了列表就会被截掉一截，或者下面空出一截。
        assert_eq!(compact_height(false, true, 2, 3, None, 52.), 232.);
        // 结果多：520 封顶，列表在里面滚动。
        assert_eq!(compact_height(false, true, 5, 30, None, 52.), PANEL_MAX_HEIGHT);
        // ⌘K 菜单开着：面板至少要放得下菜单（3 个动作 = 52 + 126 + 20），否则菜单被裁掉。
        assert_eq!(compact_height(false, true, 1, 1, Some(3), 52.), 198.);
        assert_eq!(compact_height(false, true, 1, 1, Some(30), 52.), PANEL_MAX_HEIGHT);
    }

    #[test]
    fn section_count_matches_the_headings_the_list_draws() {
        // 高度按小节标题数算：和渲染时起标题的规则（分组名变了且不为空）不一致，高度就对不上。
        let item = |badge: &str| Item {
            badge: badge.into(),
            ..Item::blank()
        };
        assert_eq!(section_count(&[]), 0);
        assert_eq!(
            section_count(&[item("应用"), item("应用"), item("命令"), item(""), item("命令")]),
            3
        );
    }

    fn in_section(id: &str, badge: &str) -> Item {
        Item {
            badge: badge.into(),
            ..item(id, false)
        }
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    #[test]
    fn typing_moves_the_selection_to_the_new_first_result() {
        // 打 `pr` 时第一条是 Processes；再打一个 `e`，第一条成了「预览」，Processes 还在列表里。
        // 选中项要是按 id 留在 Processes 上，用户看着第一条按回车，打开的却不是它。
        let after_pre = [item("apps:preview", false), item("processes:open", false)];
        let fresh = is_new_list(false, "pr", "pre");
        assert!(fresh);
        assert_eq!(selection_after_refresh(&after_pre, Some("processes:open"), fresh), 0);
        // 同一个输入的后台刷新（每秒一次、文件晚到）：用户按 ↓ 选的那条不能被拉回第一条。
        let refreshed = is_new_list(false, "pre", "pre");
        assert!(!refreshed);
        assert_eq!(selection_after_refresh(&after_pre, Some("processes:open"), refreshed), 1);
        // 进入范围、切换筛选时输入可能没变，靠标记。
        assert!(is_new_list(true, "", ""));
    }

    #[test]
    fn late_sections_are_appended_so_rows_already_on_screen_stay_put() {
        // 第一次搜 `report`：应用、网页搜索先出来，Spotlight 一两秒后才返回文件。引擎按分数把
        // 「文件」排到「网页搜索」前面；照这个顺序画，用户正看着（或已经选中）的行会被往下挤。
        let shown = [in_section("apps:reporter", "应用"), in_section("web:google", "网页搜索")];
        let from_engine = vec![
            in_section("apps:reporter", "应用"),
            in_section("files:/a/report.pdf", "文件"),
            in_section("files:/a/REPORT.md", "文件"),
            in_section("web:google", "网页搜索"),
        ];
        let kept = keep_section_order(&shown, from_engine);
        assert_eq!(
            ids(&kept),
            ["apps:reporter", "web:google", "files:/a/report.pdf", "files:/a/REPORT.md"]
        );
        // 已有的小节里多了一条（索引刚建完）：小节内仍按引擎的顺序，不拆出第二个同名小节。
        let grown = vec![
            in_section("apps:reporter", "应用"),
            in_section("apps:reports", "应用"),
            in_section("web:google", "网页搜索"),
        ];
        assert_eq!(
            ids(&keep_section_order(&shown, grown)),
            ["apps:reporter", "apps:reports", "web:google"]
        );
        // 之前什么都没有：就是引擎给的顺序。
        let first = vec![in_section("web:google", "网页搜索"), in_section("apps:reporter", "应用")];
        assert_eq!(ids(&keep_section_order(&[], first)), ["web:google", "apps:reporter"]);
    }

    #[test]
    fn a_translation_requested_before_the_text_changed_is_discarded() {
        // 输入即译：「hello」的请求还在路上，原文改成了「hello world」。新请求要等防抖到点才发，
        // 这期间旧请求回来——它的译文对不上现在的原文，不能显示（更不能被复制走）。
        let mut runs = FormRuns::default();
        let hello = runs.start();
        assert!(runs.is_current(hello));
        runs.supersede();
        assert!(!runs.is_current(hello), "原文一改，在途的请求就作废");
        // 防抖到点后发的新请求才算数；它发出去以后，更早的请求仍然作废。
        let hello_world = runs.start();
        assert!(runs.is_current(hello_world));
        assert!(!runs.is_current(hello));
    }

    #[test]
    fn the_panel_morphs_only_when_it_is_already_on_screen() {
        // 进出范围（宽 600↔720）时面板在眼前变形；
        let (visible, settled) = (true, true);
        assert_eq!(resize_transition(visible, settled, true, false), Resize::Morph);
        assert_eq!(resize_transition(visible, settled, false, true), Resize::Morph);
        // 根搜索里结果多了少了，只变高度。
        assert_eq!(resize_transition(visible, settled, true, true), Resize::Height);
        // 唤起时带着上次的范围、或为展示结果重新弹出：面板出现的那一下必须就是最终尺寸，
        // 否则每次唤起都要看它从一行长成整块。
        assert_eq!(resize_transition(visible, false, true, false), Resize::Jump);
        // 收起：窗口已经不在屏幕上，直接缩回一行。
        assert_eq!(resize_transition(false, true, false, true), Resize::Jump);
        assert_eq!(resize_transition(false, true, true, true), Resize::Jump);
    }

    #[test]
    fn long_action_names_give_way_to_the_subtitle() {
        // 选中行右侧写着回车做什么。动作名很长时（网页搜索的「在浏览器中打开」）它会把网址挤成半截，
        // 选中的那行反而比没选中的少了信息：这时只留键帽。
        assert!(hint_shows_title("打开"));
        assert!(hint_shows_title("Open"));
        assert!(hint_shows_title("Paste"));
        assert!(hint_shows_title("复制结果"));
        assert!(!hint_shows_title("在浏览器中打开"));
        assert!(!hint_shows_title("Open in Browser"));
    }

    #[test]
    fn escape_closes_the_extension_list_before_the_panel() {
        // 空输入按 Tab 调出扩展列表后，Esc 先回到原来的输入（和 ⌘K 菜单一样逐层退），再按才收起面板。
        assert_eq!(on_escape(false, None, true), Escape::CloseExtensions);
        assert_eq!(on_escape(false, None, false), Escape::Hide);
        // 进了范围以后扩展列表已经不在了，Esc 照常是「返回」。
        assert_eq!(on_escape(false, Some("translate"), false), Escape::ExitScope);
    }

    #[test]
    fn text_turns_white_only_on_the_row_the_plate_mostly_covers() {
        // 按 ↓ 后底板从第 1 行（0–40）滑向第 2 行（40–80）。浅色下选中文字是白的：
        // 底板还没到就把第 2 行变白，字会落在浅色面板上看不见；所以谁被盖住大半谁才变白。
        let rows = [(0., 40.), (40., 40.)];
        let lit = |plate_top: f32| rows.map(|(top, height)| plate_covers(plate_top, 40., top, height));
        assert_eq!(lit(0.), [true, false]);
        assert_eq!(lit(12.), [true, false], "刚起步：字还在第 1 行上");
        assert_eq!(lit(28.), [false, true], "过半：换到第 2 行");
        assert_eq!(lit(40.), [false, true]);
        // 正好一半时两行都不算过半，但绝不会两行同时变白。
        assert_eq!(lit(20.), [false, false]);
        // 行高不同（双行 50、单行 40）时按各自的一半算。
        assert!(!plate_covers(30., 40., 0., 50.));
        assert!(plate_covers(20., 50., 0., 50.));
    }

    #[test]
    fn the_selection_plate_trusts_last_frames_rows_only_while_the_list_is_unchanged() {
        // 选中底板按上一帧量出来的行位置定位。每秒的后台刷新会换一批内容相同的结果：指纹不变，
        // 底板不用让位（否则每秒闪一下）。行多了少了、小节变了、单行变双行，位置就不作数了。
        let list = [in_section("apps:a", "应用"), in_section("apps:b", "应用")];
        let same = [in_section("apps:a", "应用"), in_section("apps:b", "应用")];
        assert_eq!(list_layout_key(true, &list), list_layout_key(true, &same));
        let reordered = [in_section("apps:b", "应用"), in_section("apps:a", "应用")];
        assert_ne!(list_layout_key(true, &list), list_layout_key(true, &reordered));
        let regrouped = [in_section("apps:a", "应用"), in_section("apps:b", "文件")];
        assert_ne!(list_layout_key(true, &list), list_layout_key(true, &regrouped));
        let mut taller = [in_section("apps:a", "应用"), in_section("apps:b", "应用")];
        taller[1].subtitle = "/Applications/B.app".into();
        assert_ne!(list_layout_key(true, &list), list_layout_key(true, &taller));
        // 根搜索和范围里的行高不同。
        assert_ne!(list_layout_key(true, &list), list_layout_key(false, &list));
    }

    #[test]
    fn tab_finds_the_extension_of_the_selected_item() {
        // Tab 进入选中项所属的扩展：首页「最近使用」里的项也要认得出来源。
        assert_eq!(provider_of("translate:open"), Some("translate"));
        assert_eq!(provider_of("recent:clipboard:open"), Some("clipboard"));
        assert_eq!(provider_of("screenshot:ocr-file:/tmp/a:b.png"), Some("screenshot"));
        assert_eq!(provider_of("no-provider"), None);
    }
}
