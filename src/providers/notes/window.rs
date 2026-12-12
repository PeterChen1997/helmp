//! 便签窗口、边缘书签队列调度、自定义指针拖拽吸边与原地 IME 编辑。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::markdown;
use super::rich::{Colors, EditorEvent, RichEditor};
use super::native::{
    self, CARD_CORNER_RADIUS, NoteFrameHandle, TAB_CORNER_RADIUS, left_mouse_pressed,
    mouse_location_tl, offscreen,
};
use super::screen::{
    DisplayInfo, all_screens, card_size, clamp_floating, clamp_resize, default_floating_frame,
    expanded_frame_for_docked, resolve_display, screen_for_frame,
};
use super::store::{self, Edge, Frame, Note, Placement, TAB_W};
use crate::i18n::tr;
use crate::style::{self, Palette};
use crate::telemetry::{self, NoteEvent};

/// 拖拽靠近屏幕边缘多少 pt 时吸附。
pub const SNAP_THRESHOLD: f64 = 16.0;
/// 鼠标移到耳标上多久后展开。
const HOVER_OPEN_DELAY: Duration = Duration::from_millis(150);
/// 移出展开卡片多久后校验鼠标位置并收起。
const HOVER_CLOSE_DELAY: Duration = Duration::from_millis(90);
/// 编辑停顿多久自动落盘。
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
/// 保存失败后的自动重试间隔。
const SAVE_RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// 超过多少 pt 才算拖拽，避免轻点误拖。
const DRAG_THRESHOLD: f64 = 4.0;
const DRAG_TICK: Duration = Duration::from_millis(8);
/// 卡片标题栏高度（含底边线）与正文区内边距：原生编辑器按这些摆在正文区上。
const HEADER_H: f64 = 29.0;
const BODY_TOP: f64 = HEADER_H + 8.0;
const BODY_PAD_X: f64 = 11.0;
const BODY_PAD_BOTTOM: f64 = 14.0;
/// 窗口窄于这个宽度时（过渡中）不显示原生编辑器。
const MIN_EDITOR_W: f64 = 160.0;
/// 停靠便签耳标 ↔ 卡片的窗口过渡时长与帧间隔：和面板变形用同一组（见 `crate::motion`）。
const DOCK_ANIM: Duration = crate::motion::BASE;
const ANIM_TICK: Duration = crate::motion::FRAME;

/// 供 `Provider` 线程只读查询的内存快照（主线程更新完便签后同步刷新）。
static SNAPSHOT: OnceLock<RwLock<Vec<Note>>> = OnceLock::new();
/// 菜单栏轮询用：全部便签是否处于隐藏态。
static ALL_HIDDEN: AtomicBool = AtomicBool::new(false);
/// 菜单栏轮询用：便签隐藏状态或桌面数量变化时加一。
static MENU_GENERATION: AtomicU64 = AtomicU64::new(0);
/// 便签当前没能写到磁盘（保存失败或启动时读不出文件）：卡片和便签 Scope 据此显示提示。
static SAVE_FAILED: AtomicBool = AtomicBool::new(false);
/// 快照是否已初始化（用于无头 CLI 懒加载）。
static INITIALIZED: AtomicBool = AtomicBool::new(false);
/// 防止异步布局应用任务乱序覆盖。
static LAYOUT_SEQ: AtomicU64 = AtomicU64::new(0);
/// 录屏演示时固定住悬停展开（指针不在卡片上，悬停轮询会立刻把它收回去）。
static DEMO_PIN_HOVER: AtomicBool = AtomicBool::new(false);
/// `HELMP_SELF_TEST` 选中的目标便签 id。
static SELF_TEST_NOTE_ID: OnceLock<RwLock<Option<String>>> = OnceLock::new();

fn self_test_note_lock() -> &'static RwLock<Option<String>> {
    SELF_TEST_NOTE_ID.get_or_init(|| RwLock::new(None))
}

fn ordered_visible_notes(mgr: &NotesManager) -> Vec<&Note> {
    let mut visible: Vec<&Note> = mgr
        .notes
        .iter()
        .filter(|n| !matches!(n.placement, Placement::Archived))
        .collect();
    visible.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    visible
}

pub fn self_test_select(index: usize, cx: &mut App) -> bool {
    ensure_manager(cx);
    let mgr = cx.global::<NotesManager>();
    let selected = ordered_visible_notes(mgr).get(index).map(|n| n.id.clone());
    *self_test_note_lock().write().expect("self test note lock") = selected.clone();
    selected.is_some()
}

/// 图形自检：选中第 `index` 张可见便签并进入编辑态，返回对应窗口句柄。
pub fn self_test_begin_edit(index: usize, cx: &mut App) -> Option<AnyWindowHandle> {
    if !self_test_select(index, cx) {
        return None;
    }
    let id = self_test_note_lock()
        .read()
        .expect("self test note lock")
        .clone()?;
    begin_edit(&id, cx);
    self_test_target(cx)
}

/// 图形自检：往正在编辑的便签里「上屏」一段文字（走 NSTextView 的 insertText，和输入法上屏同一路径）。
pub fn self_test_insert_text(text: &str, cx: &mut App) -> bool {
    let Some(id) = cx.global::<NotesManager>().editing_id.clone() else {
        return false;
    };
    let Some(view) = cx.global::<NotesManager>().windows.get(&id).map(|e| e.view.clone()) else {
        return false;
    };
    view.read(cx).editor.as_ref().is_some_and(|editor| {
        editor.insert_text_for_test(text);
        true
    })
}

/// 图形自检：对正在编辑的便签的原生编辑器做点什么（真实 NSEvent 按键 / 鼠标、读写选区）；
/// 没有正在编辑的便签时用 `note:<n>` 选中的那张（还没进编辑，用来测「第一下点击 / 拖动」）。
pub fn self_test_with_editor<R>(cx: &mut App, f: impl FnOnce(&RichEditor) -> R) -> Option<R> {
    let selected = self_test_note_lock().read().expect("self test note lock").clone();
    let id = cx.global::<NotesManager>().editing_id.clone().or(selected)?;
    let view = cx.global::<NotesManager>().windows.get(&id).map(|e| e.view.clone())?;
    view.read(cx).editor.as_ref().map(f)
}

/// 图形演示（录屏取证用，`HELMP_SELF_TEST_NOTES_DEMO`）：依次悬停展开中间 / 顶部耳标（看让位动画）、
/// 编辑中间那张并写入 Markdown、退出编辑看渲染、改大小，每步打印状态；最后退出。
pub fn self_test_demo(cx: &mut App) {
    ensure_manager(cx);
    let ids: Vec<String> = ordered_visible_notes(cx.global::<NotesManager>())
        .into_iter()
        .map(|n| n.id.clone())
        .collect();
    let (Some(mid), Some(top)) = (ids.get(2).cloned(), ids.first().cloned()) else {
        println!("self-test notes-demo: 需要至少 3 张便签");
        cx.quit();
        return;
    };
    DEMO_PIN_HOVER.store(true, Ordering::Relaxed);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let report = |label: &str, cx: &mut AsyncApp| {
            let state = cx.update(self_test_debug_state);
            println!("self-test notes-demo {label}: {state}");
        };
        cx.background_executor().timer(Duration::from_millis(1200)).await;
        cx.update(|cx| set_hovered_dock(Some(mid.clone()), cx));
        cx.background_executor().timer(Duration::from_millis(1300)).await;
        report("hover-mid", cx);
        cx.update(|cx| set_hovered_dock(None, cx));
        cx.background_executor().timer(Duration::from_millis(1000)).await;
        cx.update(|cx| set_hovered_dock(Some(top.clone()), cx));
        cx.background_executor().timer(Duration::from_millis(1300)).await;
        report("hover-top", cx);
        cx.update(|cx| set_hovered_dock(None, cx));
        cx.background_executor().timer(Duration::from_millis(1000)).await;
        cx.update(|cx| {
            set_hovered_dock(Some(mid.clone()), cx);
            begin_edit(&mid, cx);
        });
        cx.background_executor().timer(Duration::from_millis(500)).await;
        cx.update(|cx| self_test_insert_text("\n- [ ] 新任务 **加粗** 和 `code`", cx));
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        report("editing", cx);
        cx.update(|cx| finish_edit_window(&mid, EditEndMode::EndSessionNoReturn, cx));
        cx.update(|cx| set_hovered_dock(Some(mid.clone()), cx));
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        report("rendered", cx);
        let frame = cx.update(|cx| {
            cx.global::<NotesManager>()
                .windows
                .get(&mid)
                .and_then(|e| e.native.as_ref()?.frame_tl())
        });
        if let Some(frame) = frame {
            cx.update(|cx| commit_resize(&mid, Frame { w: 420.0, h: 340.0, ..frame }, cx));
        }
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        report("resized", cx);
        cx.update(|cx| set_hovered_dock(None, cx));
        cx.background_executor().timer(Duration::from_millis(1000)).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

pub fn self_test_clear() {
    *self_test_note_lock().write().expect("self test note lock") = None;
}

pub fn self_test_target(cx: &mut App) -> Option<AnyWindowHandle> {
    if !cx.has_global::<NotesManager>() {
        return None;
    }
    let mgr = cx.global::<NotesManager>();
    if let Some(id) = self_test_note_lock()
        .read()
        .expect("self test note lock")
        .as_deref()
        && let Some(entry) = mgr.windows.get(id)
    {
        return Some(entry.handle);
    }
    mgr.editing_id
        .as_deref()
        .and_then(|id| mgr.windows.get(id))
        .map(|e| e.handle)
}

pub fn self_test_debug_state(cx: &mut App) -> String {
    if !cx.has_global::<NotesManager>() {
        return "uninitialized".into();
    }
    let (total, windows, hidden_all, editing_id, hovered_dock_id, rows) = {
        let mgr = cx.global::<NotesManager>();
        let rows: Vec<_> = ordered_visible_notes(mgr)
            .into_iter()
            .enumerate()
            .map(|(idx, note)| {
                let placement = match &note.placement {
                    Placement::Docked { edge, order, .. } => format!("docked({edge:?}#{order})"),
                    Placement::Floating { frame, .. } => {
                        format!("float({:.0},{:.0},{:.0}x{:.0})", frame.x, frame.y, frame.w, frame.h)
                    }
                    Placement::Archived => "archived".into(),
                };
                let win_info = mgr.windows.get(&note.id).map(|entry| {
                    let frame = entry
                        .native
                        .as_ref()
                        .and_then(|h| h.frame_tl())
                        .map(|f| format!("{:.0},{:.0},{:.0}x{:.0}", f.x, f.y, f.w, f.h))
                        .unwrap_or_else(|| "none".into());
                    (entry.handle, entry.view.clone(), frame)
                });
                (idx, note.id.clone(), note.text.clone(), placement, win_info)
            })
            .collect();
        (
            mgr.notes.len(),
            mgr.windows.len(),
            mgr.hidden_all,
            mgr.editing_id.clone(),
            mgr.hovered_dock_id.clone(),
            rows,
        )
    };
    let mut parts = Vec::new();
    for (idx, id, text, placement, win_info) in rows {
        let (frame_desc, state_desc) = if let Some((handle, view, frame)) = win_info {
            let (exp, ed, hov, key) = handle
                .update(cx, |_, window, cx| {
                    let w = view.read(cx);
                    let is_key = crate::panel::ns_window(window).is_some_and(|n| n.isKeyWindow());
                    (w.expanded, w.editing, w.hovered, is_key)
                })
                .unwrap_or((false, false, false, false));
            (frame, format!("exp={exp} ed={ed} hov={hov} key={key}"))
        } else {
            ("nowin".into(), "-".into())
        };
        parts.push(format!(
            "[{idx} id={} {placement} frame={frame_desc} {state_desc} text={:?}]",
            &id[..8.min(id.len())],
            text
        ));
    }
    format!(
        "total={} windows={} hidden={} editing={:?} hovered={:?} items=[{}]",
        total,
        windows,
        hidden_all,
        editing_id.as_deref().map(|s| &s[..8.min(s.len())]),
        hovered_dock_id.as_deref().map(|s| &s[..8.min(s.len())]),
        parts.join(", ")
    )
}

fn snapshot_lock() -> &'static RwLock<Vec<Note>> {
    SNAPSHOT.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn snapshot() -> Vec<Note> {
    let lock = snapshot_lock();
    let guard = lock.read().expect("notes snapshot poisoned");
    if guard.is_empty() && !INITIALIZED.load(Ordering::Relaxed) {
        drop(guard);
        let loaded = store::load();
        let mut w = lock.write().expect("notes snapshot poisoned");
        if !INITIALIZED.swap(true, Ordering::Relaxed) {
            *w = loaded;
        }
        return w.clone();
    }
    guard.clone()
}

fn set_snapshot(notes: &[Note]) {
    INITIALIZED.store(true, Ordering::Relaxed);
    *snapshot_lock().write().expect("notes snapshot poisoned") = notes.to_vec();
}

/// 便签是否还没写到磁盘（保存失败正在重试，或启动时读不出便签文件）。
pub fn save_failed() -> bool {
    SAVE_FAILED.load(Ordering::Relaxed)
}

pub fn all_hidden() -> bool {
    ALL_HIDDEN.load(Ordering::Relaxed)
}

pub fn menu_generation() -> u64 {
    MENU_GENERATION.load(Ordering::Relaxed)
}

/// 由 `Outcome::Notes` 分发到界面主线程执行的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesRequest {
    /// 新建便签：`docked = true` 时直接吸到主显示器右侧队尾；`enter_edit = true` 时展开并进入编辑。
    Create {
        text: String,
        docked: bool,
        enter_edit: bool,
    },
    /// 从 Scope 把归档或桌面上的便签钉回桌面（归档的吸到主屏右侧队尾；已在桌面则取消隐藏并展开）。
    PinToDesktop(String),
    /// 永久删除一条便签。
    Delete(String),
    /// 保存失败后由用户触发立即重试（平时每 [`SAVE_RETRY_INTERVAL`] 自动重试）。
    RetrySave,
}

impl NotesRequest {
    pub fn describe(&self) -> String {
        match self {
            NotesRequest::Create { docked, .. } => format!("create(docked={docked})"),
            NotesRequest::PinToDesktop(id) => format!("pin({id})"),
            NotesRequest::Delete(id) => format!("delete({id})"),
            NotesRequest::RetrySave => "retry-save".into(),
        }
    }
}

struct WindowEntry {
    handle: AnyWindowHandle,
    view: Entity<NoteWindow>,
    native: Option<NoteFrameHandle>,
    visible: bool,
}

struct ScreenObserver {
    _gpui: Subscription,
    _native: native::NotificationObserver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditEndMode {
    /// 便签之间转移编辑：退出旧便签编辑态，保留外层会话捕获的归还 PID 与 hand-over。
    TransferToAnotherNote,
    /// 编辑会话结束但不主动归还焦点（失焦到其他 App / 窗口、拖拽、菜单栏收边/隐藏、退出应用）。
    EndSessionNoReturn,
    /// 编辑会话结束并把焦点归还给编辑前记录的 App（Esc、归档或删除正在编辑的便签）。
    EndSessionReturnFocus,
}

#[derive(Debug, Clone)]
struct HoverCandidate {
    id: String,
    frame: Frame,
    visible: bool,
}

/// 全局便签管理器（主线程 `Global`）：持有真源 `notes`、各窗口句柄、悬停与编辑协调态。
pub struct NotesManager {
    notes: Vec<Note>,
    windows: HashMap<String, WindowEntry>,
    hidden_all: bool,
    hovered_dock_id: Option<String>,
    editing_id: Option<String>,
    editing_return_pid: i32,
    dirty_save: bool,
    save_retry_running: bool,
    hover_poll_running: bool,
    /// 上次同步时展开的停靠便签，用来判断耳标是在让位 / 归位（要滑动）还是队列重排（直接到位）。
    last_open_docked: Option<String>,
    hover_candidate: Option<(String, Instant)>,
    unhover_started: Option<(String, Instant)>,
    screen_observer: Option<ScreenObserver>,
}

impl Global for NotesManager {}

impl NotesManager {
    fn new(notes: Vec<Note>) -> Self {
        set_snapshot(&notes);
        Self::from_notes(notes)
    }

    fn from_notes(notes: Vec<Note>) -> Self {
        Self {
            notes,
            windows: HashMap::new(),
            hidden_all: false,
            hovered_dock_id: None,
            editing_id: None,
            editing_return_pid: 0,
            dirty_save: false,
            save_retry_running: false,
            hover_poll_running: false,
            last_open_docked: None,
            hover_candidate: None,
            unhover_started: None,
            screen_observer: None,
        }
    }

    fn start_edit_session(&mut self, id: &str, capture_pid: impl FnOnce() -> i32) -> Option<i32> {
        self.editing_id = Some(id.to_string());
        if self.editing_return_pid == 0 {
            let pid = capture_pid();
            self.editing_return_pid = pid;
            if pid != 0 {
                return Some(pid);
            }
        }
        None
    }

    fn end_edit_session(&mut self, id: &str, mode: EditEndMode) -> (i32, bool) {
        if self.editing_id.as_deref() == Some(id) {
            self.editing_id = None;
        }
        match mode {
            EditEndMode::TransferToAnotherNote => (0, false),
            EditEndMode::EndSessionNoReturn => {
                self.editing_return_pid = 0;
                (0, true)
            }
            EditEndMode::EndSessionReturnFocus => {
                let pid = std::mem::take(&mut self.editing_return_pid);
                (pid, true)
            }
        }
    }

    fn apply_text_edit(&mut self, id: &str, text: String, update_global_snapshot: bool) -> bool {
        let Some(note) = self.notes.iter_mut().find(|n| n.id == id) else {
            return false;
        };
        if note.text == text {
            return false;
        }
        note.text = text;
        note.updated_at = now_unix_secs();
        self.dirty_save = true;
        if update_global_snapshot {
            set_snapshot(&self.notes);
        }
        true
    }

    /// `save_fn` 返回是否写盘成功；失败时保留 dirty，下一次防抖或退出冲刷会再试。
    fn flush_dirty_with(&mut self, save_fn: impl FnOnce(&[Note]) -> bool) {
        if self.dirty_save {
            self.dirty_save = !save_fn(&self.notes);
        }
    }

    fn step_dock_hover(
        &mut self,
        mx: f64,
        my: f64,
        now: Instant,
        candidates: &[HoverCandidate],
    ) -> (Option<String>, Option<String>) {
        let mut clear_open = None;
        if let Some(open_id) = self.hovered_dock_id.clone() {
            let inside_open = candidates
                .iter()
                .find(|c| c.visible && c.id == open_id)
                .is_some_and(|c| point_in_frame(mx, my, c.frame, 4.0));
            if inside_open {
                self.unhover_started = None;
                self.hover_candidate = None;
                return (None, None);
            }
            let close_now = match &self.unhover_started {
                Some((id, since)) if id == &open_id => {
                    now.saturating_duration_since(*since) >= HOVER_CLOSE_DELAY
                }
                _ => {
                    self.unhover_started = Some((open_id.clone(), now));
                    false
                }
            };
            if close_now {
                self.unhover_started = None;
                clear_open = Some(open_id);
            }
        } else {
            self.unhover_started = None;
        }

        let hit_id = candidates
            .iter()
            .find(|c| {
                c.visible
                    && self.hovered_dock_id.as_deref() != Some(c.id.as_str())
                    && point_in_frame(mx, my, c.frame, 2.0)
            })
            .map(|c| c.id.clone());

        let Some(hit_id) = hit_id else {
            self.hover_candidate = None;
            return (clear_open, None);
        };

        let open_now = match &self.hover_candidate {
            Some((id, since)) if id == &hit_id => {
                now.saturating_duration_since(*since) >= HOVER_OPEN_DELAY
            }
            _ => {
                self.hover_candidate = Some((hit_id.clone(), now));
                false
            }
        };
        if open_now {
            self.hover_candidate = None;
            self.unhover_started = None;
            return (clear_open, Some(hit_id));
        }
        (clear_open, None)
    }
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// 启动时调用一次：载入 `notes.json`，在各自原显示器（缺屏回退主屏同侧）恢复所有非归档便签。
pub fn restore_on_launch(cx: &mut App) {
    let notes = store::load();
    cx.set_global(NotesManager::new(notes));
    // 读不出便签文件时这里会亮起提示并开始定时重读。
    flush_dirty_save(cx);
    ensure_screen_observer(cx);
    sync_all_windows(cx);
}

fn ensure_manager(cx: &mut App) {
    if !cx.has_global::<NotesManager>() {
        let notes = store::load();
        cx.set_global(NotesManager::new(notes));
        flush_dirty_save(cx);
    }
    ensure_screen_observer(cx);
}

fn ensure_screen_observer(cx: &mut App) {
    if !cx.has_global::<NotesManager>() || cx.global::<NotesManager>().screen_observer.is_some() {
        return;
    }
    let (tx, rx) = async_channel::bounded::<()>(1);
    let tx_gpui = tx.clone();
    let gpui_sub = cx.observe_displays(move |_, _| {
        let _ = tx_gpui.try_send(());
    });
    let native_sub = native::observe_screen_parameters(move || {
        let _ = tx.try_send(());
    });
    cx.global_mut::<NotesManager>().screen_observer = Some(ScreenObserver {
        _gpui: gpui_sub,
        _native: native_sub,
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        while rx.recv().await.is_ok() {
            while rx.try_recv().is_ok() {}
            cx.update(handle_screens_changed);
        }
    })
    .detach();
}

fn handle_screens_changed(cx: &mut App) {
    if !cx.has_global::<NotesManager>() {
        return;
    }
    let screens = current_screens();
    if screens.is_empty() {
        return;
    }
    sync_all_windows_for_screens(&screens, cx);
}

/// 处理来自启动器 / 全局快捷键的便签请求（主线程）。
pub fn handle(request: NotesRequest, cx: &mut App) {
    ensure_manager(cx);
    match request {
        NotesRequest::Create {
            text,
            docked,
            enter_edit,
        } => create_note(text, docked, enter_edit, cx),
        NotesRequest::PinToDesktop(id) => pin_to_desktop(&id, cx),
        NotesRequest::Delete(id) => delete_note(&id, cx),
        NotesRequest::RetrySave => retry_save(cx),
    }
}

/// 菜单栏「全部收边」：退出编辑、取消隐藏，将全部桌面便签收到各自所在屏幕（优先右侧）队列。
pub fn dock_all(cx: &mut App) {
    ensure_manager(cx);
    exit_any_edit(EditEndMode::EndSessionNoReturn, cx);
    let screens = current_screens();
    let Some(primary) = screens.first().cloned() else {
        return;
    };
    let docked_count = {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.hovered_dock_id = None;
        if mgr.hidden_all {
            mgr.hidden_all = false;
            ALL_HIDDEN.store(false, Ordering::Relaxed);
            MENU_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        // 先记下自由浮窗要吸往的屏幕与目标，避免在迭代同时 mutable 借用两次。
        let updates: Vec<(usize, Edge, String)> = mgr
            .notes
            .iter()
            .enumerate()
            .filter_map(|(idx, note)| match note.placement {
                Placement::Floating { frame } => {
                    let screen = screen_for_frame(&screens, frame).unwrap_or(&primary);
                    let edge = store::snap_edge(frame, screen.visible, f64::INFINITY)
                        .unwrap_or(Edge::Right);
                    Some((idx, edge, screen.uuid.clone()))
                }
                _ => None,
            })
            .collect();
        let count = updates.len();
        for (idx, edge, display) in updates {
            let order = store::next_order(&mgr.notes, edge, &display);
            mgr.notes[idx].placement = Placement::Docked {
                edge,
                display,
                order,
            };
            mgr.notes[idx].updated_at = now_unix_secs();
        }
        if count > 0 {
            mgr.dirty_save = true;
            set_snapshot(&mgr.notes);
        }
        count
    };
    flush_dirty_save(cx);
    // 口径与逐张拖动吸边一致：每张由 Floating 变为 Docked 的便签记一次 `NoteEvent::Docked`（仅传枚举）。
    for _ in 0..docked_count {
        telemetry::note(NoteEvent::Docked);
    }
    sync_all_windows(cx);
}

/// 菜单栏「隐藏 / 显示全部便签」。
pub fn toggle_visibility(cx: &mut App) {
    ensure_manager(cx);
    let hide_now = !cx.global::<NotesManager>().hidden_all;
    if hide_now {
        exit_any_edit(EditEndMode::EndSessionNoReturn, cx);
    }
    {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.hidden_all = hide_now;
        mgr.hovered_dock_id = None;
        ALL_HIDDEN.store(hide_now, Ordering::Relaxed);
        MENU_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    sync_all_windows(cx);
}

fn current_screens() -> Vec<DisplayInfo> {
    objc2::MainThreadMarker::new()
        .map(all_screens)
        .unwrap_or_default()
}

fn create_note(text: String, docked: bool, enter_edit: bool, cx: &mut App) {
    let screens = current_screens();
    let Some(primary) = screens.first() else {
        eprintln!("helmp: 没有可用显示器，无法创建便签");
        return;
    };
    let now = now_unix_secs();
    let note = {
        let mgr = cx.global_mut::<NotesManager>();
        if mgr.hidden_all {
            mgr.hidden_all = false;
            ALL_HIDDEN.store(false, Ordering::Relaxed);
            MENU_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        let placement = if docked {
            let order = store::next_order(&mgr.notes, Edge::Right, &primary.uuid);
            Placement::Docked {
                edge: Edge::Right,
                display: primary.uuid.clone(),
                order,
            }
        } else {
            Placement::Floating {
                frame: default_floating_frame(primary.visible),
            }
        };
        let note = store::new_note(&text, now, placement);
        let cloned = note.clone();
        mgr.notes.push(note);
        mgr.dirty_save = true;
        set_snapshot(&mgr.notes);
        telemetry::note(NoteEvent::Created);
        cloned
    };
    flush_dirty_save(cx);
    let id = note.id.clone();
    if enter_edit {
        cx.global_mut::<NotesManager>().hovered_dock_id =
            matches!(note.placement, Placement::Docked { .. }).then(|| id.clone());
    }
    sync_all_windows(cx);
    if enter_edit {
        begin_edit(&id, cx);
    }
}

fn pin_to_desktop(id: &str, cx: &mut App) {
    let screens = current_screens();
    let Some(primary) = screens.first() else {
        return;
    };
    let mut found = false;
    let mut was_archived = false;
    {
        let mgr = cx.global_mut::<NotesManager>();
        if mgr.hidden_all {
            mgr.hidden_all = false;
            ALL_HIDDEN.store(false, Ordering::Relaxed);
            MENU_GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        let next = store::next_order(&mgr.notes, Edge::Right, &primary.uuid);
        if let Some(note) = mgr.notes.iter_mut().find(|n| n.id == id) {
            found = true;
            if matches!(note.placement, Placement::Archived) {
                was_archived = true;
                note.placement = Placement::Docked {
                    edge: Edge::Right,
                    display: primary.uuid.clone(),
                    order: next,
                };
                note.updated_at = now_unix_secs();
            }
        }
        if was_archived {
            mgr.dirty_save = true;
            set_snapshot(&mgr.notes);
        }
    }
    flush_dirty_save(cx);
    if !found {
        return;
    }
    cx.global_mut::<NotesManager>().hovered_dock_id = Some(id.to_string());
    sync_all_windows(cx);
    begin_edit(id, cx);
}

fn delete_note(id: &str, cx: &mut App) {
    let was_editing = cx
        .global::<NotesManager>()
        .editing_id
        .as_deref()
        == Some(id);
    if was_editing {
        exit_any_edit(EditEndMode::EndSessionReturnFocus, cx);
    }
    let removed_entry = {
        let mgr = cx.global_mut::<NotesManager>();
        let before = mgr.notes.len();
        mgr.notes.retain(|n| n.id != id);
        if mgr.hovered_dock_id.as_deref() == Some(id) {
            mgr.hovered_dock_id = None;
        }
        if mgr.notes.len() < before {
            mgr.dirty_save = true;
            set_snapshot(&mgr.notes);
            telemetry::note(NoteEvent::Deleted);
        }
        mgr.windows.remove(id)
    };
    flush_dirty_save(cx);
    if let Some(entry) = removed_entry {
        let _ = entry.handle.update(cx, |_, window, _| window.remove_window());
    }
    sync_all_windows(cx);
}

fn archive_note(id: &str, cx: &mut App) {
    let was_editing = cx
        .global::<NotesManager>()
        .editing_id
        .as_deref()
        == Some(id);
    if was_editing {
        exit_any_edit(EditEndMode::EndSessionReturnFocus, cx);
    }
    let removed_entry = {
        let mgr = cx.global_mut::<NotesManager>();
        if let Some(note) = mgr.notes.iter_mut().find(|n| n.id == id) {
            note.placement = Placement::Archived;
            note.updated_at = now_unix_secs();
            mgr.dirty_save = true;
            set_snapshot(&mgr.notes);
        }
        if mgr.hovered_dock_id.as_deref() == Some(id) {
            mgr.hovered_dock_id = None;
        }
        mgr.windows.remove(id)
    };
    flush_dirty_save(cx);
    if let Some(entry) = removed_entry {
        let _ = entry.handle.update(cx, |_, window, _| window.remove_window());
    }
    sync_all_windows(cx);
}

fn begin_edit(id: &str, cx: &mut App) {
    let prev_id = cx.global::<NotesManager>().editing_id.clone();
    if prev_id.as_deref() == Some(id) {
        if let Some(entry) = cx.global::<NotesManager>().windows.get(id) {
            let view = entry.view.clone();
            let handle = entry.handle;
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |w, cx| w.focus_editor(window, cx));
            });
        }
        return;
    }
    if let Some(prev) = prev_id {
        finish_edit_window(&prev, EditEndMode::TransferToAnotherNote, cx);
    }
    let hand_over_pid = {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.start_edit_session(id, || {
            if offscreen() {
                0
            } else {
                crate::panel::app_to_return_to()
            }
        })
    };
    if let Some(pid) = hand_over_pid {
        crate::panel::hand_over_previous_app(pid);
    }
    sync_all_windows(cx);
    if let Some(entry) = cx.global::<NotesManager>().windows.get(id) {
        let view = entry.view.clone();
        let handle = entry.handle;
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |w, cx| w.enter_edit_mode(window, cx));
        });
    }
}

fn finish_edit_window(id: &str, mode: EditEndMode, cx: &mut App) {
    let entry = cx
        .global::<NotesManager>()
        .windows
        .get(id)
        .map(|e| (e.handle, e.view.clone()));
    if let Some((handle, view)) = entry {
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |w, cx| w.leave_edit_mode(window, cx));
        });
    }
    let (return_pid, clear_hand_over, ns_win) = {
        let mgr = cx.global_mut::<NotesManager>();
        let (return_pid, clear_hand_over) = mgr.end_edit_session(id, mode);
        let ns_win = mgr
            .windows
            .get(id)
            .and_then(|e| e.native.clone());
        (return_pid, clear_hand_over, ns_win)
    };
    if clear_hand_over {
        crate::panel::hand_over_previous_app(0);
    }
    if return_pid != 0 && !offscreen() {
        if let Some(handle) = ns_win {
            crate::panel::return_focus(return_pid, Some(handle.ns_window()));
        } else {
            crate::panel::return_focus(return_pid, None);
        }
    }
    flush_dirty_save(cx);
    sync_all_windows(cx);
}

fn exit_any_edit(mode: EditEndMode, cx: &mut App) {
    let current = cx.global::<NotesManager>().editing_id.clone();
    if let Some(id) = current {
        finish_edit_window(&id, mode, cx);
    }
}

/// 应用退出前同步结束正在编辑的便签并把 500ms debounce 内尚未写盘的修改落盘。
pub fn flush_on_quit(cx: &mut App) {
    if !cx.has_global::<NotesManager>() {
        return;
    }
    let current = cx.global::<NotesManager>().editing_id.clone();
    if let Some(id) = current {
        let entry = cx
            .global::<NotesManager>()
            .windows
            .get(&id)
            .map(|e| (e.handle, e.view.clone()));
        if let Some((handle, view)) = entry {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |w, cx| w.leave_edit_mode_for_quit(window, cx));
            });
        }
        let (_, clear_hand_over) = cx
            .global_mut::<NotesManager>()
            .end_edit_session(&id, EditEndMode::EndSessionNoReturn);
        if clear_hand_over {
            crate::panel::hand_over_previous_app(0);
        }
    }
    // 退出前最后试一次：读不出文件的拒写状态也在这里再重读一遍。
    retry_save(cx);
}

fn set_hovered_dock(id: Option<String>, cx: &mut App) {
    let current = cx.global::<NotesManager>().hovered_dock_id.clone();
    if current == id {
        return;
    }
    cx.global_mut::<NotesManager>().hovered_dock_id = id;
    sync_all_windows(cx);
}

fn clear_hovered_dock(id: &str, cx: &mut App) {
    if cx.global::<NotesManager>().hovered_dock_id.as_deref() == Some(id) {
        cx.global_mut::<NotesManager>().hovered_dock_id = None;
        sync_all_windows(cx);
    }
}

fn update_note_text(id: &str, text: String, cx: &mut App) {
    cx.global_mut::<NotesManager>()
        .apply_text_edit(id, text, true);
}

/// 唯一的写盘入口：有未保存的改动就写一次。失败时保留 dirty、亮起「未保存」提示，
/// 并每 [`SAVE_RETRY_INTERVAL`] 重试到成功为止（正文、新建、删除、归档、拖动、缩放都走这里）。
fn flush_dirty_save(cx: &mut App) {
    let (failed, start_retry) = {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.flush_dirty_with(store::save);
        let failed = mgr.dirty_save || store::write_blocked();
        let start_retry = failed && !mgr.save_retry_running;
        mgr.save_retry_running |= start_retry;
        (failed, start_retry)
    };
    if SAVE_FAILED.swap(failed, Ordering::Relaxed) != failed {
        // 让已打开的卡片重画，显示或收起「未保存」。
        let views: Vec<Entity<NoteWindow>> = cx
            .global::<NotesManager>()
            .windows
            .values()
            .map(|entry| entry.view.clone())
            .collect();
        for view in views {
            view.update(cx, |_, cx| cx.notify());
        }
    }
    if start_retry {
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(SAVE_RETRY_INTERVAL).await;
                let settled = cx.update(|cx| {
                    retry_save(cx);
                    let settled = !save_failed();
                    if settled {
                        cx.global_mut::<NotesManager>().save_retry_running = false;
                    }
                    settled
                });
                if settled {
                    break;
                }
            }
        })
        .detach();
    }
}

/// 重试保存。启动时没读出便签文件（拒写状态）的话先重读：读出来就把磁盘上的便签并回本场会话，再写盘。
fn retry_save(cx: &mut App) {
    if let Some(disk) = store::reload_if_blocked() {
        let recovered = {
            let mgr = cx.global_mut::<NotesManager>();
            let recovered = merge_recovered(&mut mgr.notes, disk);
            if recovered {
                mgr.dirty_save = true;
                set_snapshot(&mgr.notes);
            }
            recovered
        };
        if recovered {
            sync_all_windows(cx);
        }
    }
    flush_dirty_save(cx);
}

/// 把重读出来的磁盘便签并进内存：内存里已有的（本场会话新建或改过的）保留，磁盘上多出来的追加在后。
/// 返回是否并入了新便签。
fn merge_recovered(notes: &mut Vec<Note>, disk: Vec<Note>) -> bool {
    let before = notes.len();
    for note in disk {
        if !notes.iter().any(|n| n.id == note.id) {
            notes.push(note);
        }
    }
    notes.len() > before
}

/// 纯函数：算出所有非归档便签的目标展示形态。
#[derive(Debug, Clone, PartialEq)]
struct PlannedWindow {
    id: String,
    frame: Frame,
    radius: f64,
    visible: bool,
    order_front: bool,
    docked: bool,
    dock_edge: Option<Edge>,
    expanded: bool,
}

fn plan_windows(
    notes: &[Note],
    screens: &[DisplayInfo],
    hidden_all: bool,
    hovered_dock_id: Option<&str>,
    editing_id: Option<&str>,
) -> Vec<PlannedWindow> {
    if screens.is_empty() {
        return Vec::new();
    }
    let primary = &screens[0];
    // 先把已停靠便签按 (实际可用显示器 UUID, Edge) 分组，并按 order 升序排序，
    // 确保缺失显示器上的便签会被合并到主屏同侧一起参与 `dock_layout` 错峰排队。
    let mut groups: BTreeMap<(String, u8), Vec<&Note>> = BTreeMap::new();
    for note in notes {
        if let Placement::Docked { edge, display, .. } = &note.placement {
            let target = resolve_display(screens, display).unwrap_or(primary);
            let side = match edge {
                Edge::Left => 0,
                Edge::Right => 1,
            };
            groups.entry((target.uuid.clone(), side)).or_default().push(note);
        }
    }

    let mut docked_frames: HashMap<String, (Frame, Edge, Frame)> = HashMap::new();
    for ((display_uuid, side), mut list) in groups {
        list.sort_by_key(|note| match note.placement {
            Placement::Docked { order, .. } => order,
            _ => 0,
        });
        let edge = if side == 0 { Edge::Left } else { Edge::Right };
        let screen = resolve_display(screens, &display_uuid).unwrap_or(primary);
        let ids: Vec<&str> = list.iter().map(|n| n.id.as_str()).collect();
        let mut layout = store::dock_layout(&ids, edge, screen.visible);
        // 这一列有展开的卡片时，其余耳标让位（编辑中的优先于悬停的）。
        let open = [editing_id, hovered_dock_id]
            .into_iter()
            .flatten()
            .find_map(|id| list.iter().find(|n| n.id == id));
        if let Some(open) = open
            && let Some((_, tab)) = layout.iter().find(|(id, _)| *id == open.id)
        {
            let card = expanded_frame_for_docked(*tab, open.size, edge, screen.visible);
            layout = store::make_way(&layout, &open.id, card, screen.visible);
        }
        for (id, tab_frame) in layout {
            docked_frames.insert(id, (tab_frame, edge, screen.visible));
        }
    }

    let mut out = Vec::new();
    for note in notes {
        match &note.placement {
            Placement::Archived => continue,
            Placement::Floating { frame } => {
                let screen = screen_for_frame(screens, *frame).unwrap_or(primary);
                let clamped = clamp_floating(*frame, screen.visible);
                let editing = editing_id == Some(note.id.as_str());
                out.push(PlannedWindow {
                    id: note.id.clone(),
                    frame: clamped,
                    radius: CARD_CORNER_RADIUS,
                    visible: !hidden_all,
                    order_front: editing,
                    docked: false,
                    dock_edge: None,
                    expanded: true,
                });
            }
            Placement::Docked { edge, display, .. } => {
                let editing = editing_id == Some(note.id.as_str());
                let hovered = hovered_dock_id == Some(note.id.as_str());
                let expanded = editing || hovered;
                let screen = resolve_display(screens, display).unwrap_or(primary);
                if let Some((tab_frame, resolved_edge, visible_area)) = docked_frames.get(&note.id)
                {
                    let frame = if expanded {
                        expanded_frame_for_docked(*tab_frame, note.size, *resolved_edge, *visible_area)
                    } else {
                        *tab_frame
                    };
                    out.push(PlannedWindow {
                        id: note.id.clone(),
                        frame,
                        radius: if expanded {
                            CARD_CORNER_RADIUS
                        } else {
                            TAB_CORNER_RADIUS
                        },
                        visible: !hidden_all,
                        order_front: expanded,
                        docked: true,
                        dock_edge: Some(*resolved_edge),
                        expanded,
                    });
                } else if expanded {
                    // 即使超出队列上限被截断，从 Scope 钉回/编辑时仍要在屏幕边缘展开。
                    let fallback_tab = Frame {
                        x: match edge {
                            Edge::Left => screen.visible.x,
                            Edge::Right => screen.visible.x + screen.visible.w - TAB_W,
                        },
                        y: screen.visible.y + screen.visible.h / 2.0,
                        w: TAB_W,
                        h: store::TAB_H,
                    };
                    let frame =
                        expanded_frame_for_docked(fallback_tab, note.size, *edge, screen.visible);
                    out.push(PlannedWindow {
                        id: note.id.clone(),
                        frame,
                        radius: CARD_CORNER_RADIUS,
                        visible: !hidden_all,
                        order_front: true,
                        docked: true,
                        dock_edge: Some(*edge),
                        expanded: true,
                    });
                } else {
                    // 队列过长放不下时隐藏溢出耳标，避免越界或重叠。
                    out.push(PlannedWindow {
                        id: note.id.clone(),
                        frame: Frame {
                            x: screen.visible.x,
                            y: screen.visible.y,
                            w: TAB_W,
                            h: store::TAB_MIN_H,
                        },
                        radius: TAB_CORNER_RADIUS,
                        visible: false,
                        order_front: false,
                        docked: true,
                        dock_edge: Some(*edge),
                        expanded: false,
                    });
                }
            }
        }
    }
    out
}

/// 一个便签窗口这次同步要套用的原生几何。
struct NativeOp {
    id: String,
    handle: NoteFrameHandle,
    frame: Frame,
    radius: f64,
    visible: bool,
    order_front: bool,
    /// 耳标 ↔ 卡片要逐帧过渡时的起始帧（同步时窗口所在位置）。
    tween_from: Option<Frame>,
}

/// 同步所有非归档便签窗口：打开缺失窗口、关掉多余窗口、更新视图展示态并异步套用几何位置。
fn sync_all_windows(cx: &mut App) {
    ensure_manager(cx);
    let screens = current_screens();
    if screens.is_empty() {
        return;
    }
    sync_all_windows_for_screens(&screens, cx);
}

fn sync_all_windows_for_screens(screens: &[DisplayInfo], cx: &mut App) {
    let (plans, snapshots_by_id, hidden_all, open_changed) = {
        let mgr = cx.global_mut::<NotesManager>();
        let open = open_docked_id(
            &mgr.notes,
            mgr.editing_id.as_deref(),
            mgr.hovered_dock_id.as_deref(),
        );
        let open_changed = mgr.last_open_docked != open;
        mgr.last_open_docked = open;
        let plans = plan_windows(
            &mgr.notes,
            screens,
            mgr.hidden_all,
            mgr.hovered_dock_id.as_deref(),
            mgr.editing_id.as_deref(),
        );
        let map: HashMap<String, Note> = mgr
            .notes
            .iter()
            .map(|n| (n.id.clone(), n.clone()))
            .collect();
        (plans, map, mgr.hidden_all, open_changed)
    };

    let wanted_ids: std::collections::HashSet<String> =
        plans.iter().map(|p| p.id.clone()).collect();
    let to_remove: Vec<WindowEntry> = {
        let mgr = cx.global_mut::<NotesManager>();
        let stale: Vec<String> = mgr
            .windows
            .keys()
            .filter(|id| !wanted_ids.contains(*id))
            .cloned()
            .collect();
        stale
            .into_iter()
            .filter_map(|id| mgr.windows.remove(&id))
            .collect()
    };
    for entry in to_remove {
        let _ = entry.handle.update(cx, |_, window, _| window.remove_window());
    }

    let mut native_ops: Vec<NativeOp> = Vec::new();
    for plan in plans {
        let Some(note) = snapshots_by_id.get(&plan.id).cloned() else {
            continue;
        };
        let existing = {
            let mgr = cx.global_mut::<NotesManager>();
            mgr.windows.get_mut(&plan.id).map(|e| {
                let was_visible = e.visible;
                e.visible = plan.visible;
                (e.handle, e.view.clone(), e.native.clone(), was_visible)
            })
        };
        if let Some((handle, view, native_opt, was_visible)) = existing {
            let dragging = view.read(cx).pointer_busy();
            let _ = handle.update(cx, |_, _, cx| {
                view.update(cx, |w, cx| {
                    w.sync_state(
                        &note,
                        plan.docked,
                        plan.dock_edge,
                        plan.expanded,
                        plan.visible,
                        cx,
                    );
                });
            });
            if !dragging
                && let Some(native_handle) = native_opt
            {
                let tween_from = native_handle
                    .frame_tl()
                    .filter(|from| {
                        animates_dock_transition(
                            plan.docked,
                            was_visible,
                            *from,
                            plan.frame,
                            open_changed,
                        )
                    });
                native_ops.push(NativeOp {
                    id: plan.id.clone(),
                    handle: native_handle,
                    frame: plan.frame,
                    radius: plan.radius,
                    visible: plan.visible,
                    order_front: plan.order_front,
                    tween_from,
                });
            }
        } else if let Some(entry) = open_note_window(&note, &plan, hidden_all, cx) {
            cx.global_mut::<NotesManager>()
                .windows
                .insert(plan.id.clone(), entry);
        }
    }

    // 每次同步都作废之前排队的原生布局：删除 / 收起便签后的这次同步可能没有原生操作，
    // 不递增的话上一轮任务仍会对已 `remove_window` 的 NSWindow 调 `orderFrontRegardless`。
    let seq = LAYOUT_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    if !native_ops.is_empty() {
        cx.spawn(async move |cx: &mut AsyncApp| {
            // 推迟 1ms 等外层 `cx` 借用彻底退出后再调用 `setFrame`，避免 GPUI 尺寸变更通知重入报错。
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            if LAYOUT_SEQ.load(Ordering::Relaxed) != seq {
                return;
            }
            // 窗口在这 1ms 里被移除（删除、收起、清理过期）时，它的 NSWindow 已在关闭，不能再碰。
            let native_ops = cx.update(|cx| {
                let windows = &cx.global::<NotesManager>().windows;
                native_ops
                    .into_iter()
                    .filter(|op| windows.contains_key(&op.id))
                    .collect::<Vec<_>>()
            });
            // 耳标 ↔ 卡片在下面逐帧过渡；其余直接到位。
            let mut tweens = Vec::new();
            for op in &native_ops {
                if !op.visible {
                    op.handle.set_visible(false);
                    continue;
                }
                match op.tween_from {
                    Some(from) => tweens.push((op.handle.clone(), from, op.frame, op.radius)),
                    None => op.handle.set_frame_tl(op.frame, op.radius),
                }
                op.handle.set_visible(true);
            }
            // 先完成全部窗口布局后再置顶展开/编辑卡片，确保相邻耳标不会遮挡展开后的卡片一角。
            for op in &native_ops {
                if op.visible && op.order_front {
                    op.handle.order_front();
                }
            }
            if !tweens.is_empty() {
                // 每帧 `setFrame:display:` 会让 GPUI 按新尺寸同步重画，内容跟着窗口长大，不会先闪一帧。
                // 期间有新的同步（再次悬停、移开、删除）就让位：新一轮从当前帧继续，不会跳。
                // 系统开了「减少动态效果」：不走中间帧，下面直接设到终点。
                let animated = crate::motion::enabled();
                let start = Instant::now();
                loop {
                    if !animated {
                        break;
                    }
                    cx.background_executor().timer(ANIM_TICK).await;
                    if LAYOUT_SEQ.load(Ordering::Relaxed) != seq {
                        return;
                    }
                    let t = start.elapsed().as_secs_f64() / DOCK_ANIM.as_secs_f64();
                    if t >= 1.0 {
                        break;
                    }
                    for (handle, from, to, radius) in &tweens {
                        // 让位的耳标宽度不变，保持耳标圆角；耳标 ↔ 卡片过渡中按卡片画。
                        let r = if (from.w - to.w).abs() < 0.5 {
                            *radius
                        } else {
                            CARD_CORNER_RADIUS
                        };
                        handle.set_frame_tl(tween_frame(*from, *to, t), r);
                    }
                }
                for (handle, _, to, radius) in &tweens {
                    handle.set_frame_tl(*to, *radius);
                }
            }
            let ids: Vec<String> = native_ops.into_iter().map(|op| op.id).collect();
            cx.update(|cx| settle_collapsed(&ids, cx));
        })
        .detach();
    }

    ensure_hover_poll(cx);
}

/// 停靠便签展开 / 收起的过渡帧：ease-out cubic，`t` 截到 0..=1，`t = 1` 时精确等于目标。
fn tween_frame(from: Frame, to: Frame, t: f64) -> Frame {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return to;
    }
    let e = crate::motion::ease_out(t);
    let lerp = |a: f64, b: f64| (a + (b - a) * e).round();
    Frame {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        w: lerp(from.w, to.w),
        h: lerp(from.h, to.h),
    }
}

/// 只有原本就显示着的停靠窗口才过渡：尺寸要变（耳标 ↔ 卡片、让位时压缩）总是过渡；
/// 只挪位置的，只有展开的卡片换了（`open_changed`，即耳标在让位 / 归位）才滑过去，
/// 新建、删除带来的队列重排仍直接到位。
fn animates_dock_transition(
    docked: bool,
    was_visible: bool,
    from: Frame,
    to: Frame,
    open_changed: bool,
) -> bool {
    let resized = (from.w - to.w).abs() >= 0.5 || (from.h - to.h).abs() >= 0.5;
    let moved = (from.x - to.x).abs() >= 0.5 || (from.y - to.y).abs() >= 0.5;
    docked && was_visible && (resized || (moved && open_changed))
}

/// 这次同步哪张停靠便签是展开的（编辑中优先于悬停）；和上次不同就说明耳标要让位或归位。
fn open_docked_id(notes: &[Note], editing_id: Option<&str>, hovered_id: Option<&str>) -> Option<String> {
    [editing_id, hovered_id].into_iter().flatten().find_map(|id| {
        notes
            .iter()
            .find(|n| n.id == id && matches!(n.placement, Placement::Docked { .. }))
            .map(|n| n.id.clone())
    })
}

/// 收起过渡播完后把视图切回耳标（过渡中一直画卡片，避免耳标内容被拉伸到卡片大小）。
fn settle_collapsed(ids: &[String], cx: &mut App) {
    let views: Vec<Entity<NoteWindow>> = {
        let windows = &cx.global::<NotesManager>().windows;
        ids.iter()
            .filter_map(|id| windows.get(id).map(|e| e.view.clone()))
            .collect()
    };
    for view in views {
        view.update(cx, |w, cx| {
            if w.collapsing {
                w.collapsing = false;
                cx.notify();
            }
        });
    }
}

fn point_in_frame(mx: f64, my: f64, f: Frame, pad: f64) -> bool {
    mx >= f.x - pad && mx <= f.x + f.w + pad && my >= f.y - pad && my <= f.y + f.h + pad
}

/// 用系统全局指针坐标轮询停靠耳标的悬停与离开：后台 `NonactivatingPanel` 窗口
/// 不依赖是否激活或 `mouseEntered:` 事件即可稳定触发 150ms 悬停展开与移出收起。
fn ensure_hover_poll(cx: &mut App) {
    if offscreen() || !cx.has_global::<NotesManager>() {
        return;
    }
    let should_run = {
        let mgr = cx.global::<NotesManager>();
        !mgr.hidden_all
            && mgr.editing_id.is_none()
            && mgr
                .notes
                .iter()
                .any(|n| matches!(n.placement, Placement::Docked { .. }))
    };
    if !should_run {
        return;
    }
    {
        let mgr = cx.global_mut::<NotesManager>();
        if mgr.hover_poll_running {
            return;
        }
        mgr.hover_poll_running = true;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let keep_going = cx.update(poll_hover_step);
            if !keep_going {
                break;
            }
        }
    })
    .detach();
}

fn poll_hover_step(cx: &mut App) -> bool {
    if offscreen() || !cx.has_global::<NotesManager>() {
        return false;
    }
    let (should_stop, any_dragging, candidates) = {
        let mgr = cx.global::<NotesManager>();
        let has_docked = mgr
            .notes
            .iter()
            .any(|n| matches!(n.placement, Placement::Docked { .. }));
        let stop = mgr.hidden_all || mgr.editing_id.is_some() || !has_docked;
        let dragging = mgr.windows.values().any(|e| e.view.read(cx).pointer_busy());
        let candidates: Vec<HoverCandidate> = mgr
            .notes
            .iter()
            .filter(|n| matches!(n.placement, Placement::Docked { .. }))
            .filter_map(|n| {
                let entry = mgr.windows.get(&n.id)?;
                let frame = entry.native.as_ref()?.frame_tl()?;
                Some(HoverCandidate {
                    id: n.id.clone(),
                    frame,
                    visible: entry.visible,
                })
            })
            .collect();
        (stop, dragging, candidates)
    };
    if should_stop {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.hover_poll_running = false;
        mgr.hover_candidate = None;
        mgr.unhover_started = None;
        return false;
    }
    if any_dragging || DEMO_PIN_HOVER.load(Ordering::Relaxed) {
        return true;
    }
    let Some((mx, my)) = mouse_location_tl() else {
        return true;
    };

    let (clear_open, set_open) = cx.global_mut::<NotesManager>().step_dock_hover(
        mx,
        my,
        Instant::now(),
        &candidates,
    );
    if let Some(id) = clear_open {
        clear_hovered_dock(&id, cx);
    }
    if let Some(id) = set_open {
        set_hovered_dock(Some(id), cx);
    }
    true
}

fn open_note_window(
    note: &Note,
    plan: &PlannedWindow,
    hidden_all: bool,
    cx: &mut App,
) -> Option<WindowEntry> {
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
            size(px(plan.frame.w as f32), px(plan.frame.h as f32)),
        ))),
        ..Default::default()
    };
    let mut view_out = None;
    let note_clone = note.clone();
    let docked = plan.docked;
    let dock_edge = plan.dock_edge;
    let expanded = plan.expanded;
    let visible = !hidden_all && plan.visible;
    let opened = crate::settings::open_transparent_window(options, cx, |window, cx| {
        let entity = cx.new(|cx| {
            NoteWindow::new(note_clone, docked, dock_edge, expanded, visible, window, cx)
        });
        view_out = Some(entity.clone());
        entity
    });
    let (handle, view) = match (opened, view_out) {
        (Ok(handle), Some(view)) => (handle, view),
        (Err(err), _) => {
            eprintln!("helmp: 打开便签窗口失败：{err:#}");
            telemetry::report("notes.open_window", &err);
            return None;
        }
        (Ok(_), None) => return None,
    };
    let mut native_handle = None;
    let (tx, rx) = async_channel::unbounded::<EditorEvent>();
    let _ = handle.update(cx, |_, window, cx| {
        native::setup(window, plan.frame, plan.radius, !visible);
        native_handle = NoteFrameHandle::of(window);
        let colors = editor_colors(&style::palette(window));
        let editor = native_handle
            .as_ref()
            .and_then(|h| RichEditor::attach(h.ns_window(), &note.text, colors, tx));
        if editor.is_none() {
            // 挂不上原生编辑器时卡片退回纯文本显示，不能编辑；上报以便排查。
            telemetry::report("notes.editor_attach", &anyhow::anyhow!("便签原生编辑器挂载失败"));
        }
        view.update(cx, |w, cx| {
            w.editor = editor;
            cx.notify();
        });
    });
    // 原生编辑器的事件回到 GPUI 主循环里处理；窗口关掉后编辑器释放、channel 关闭，任务随之结束。
    let weak = view.downgrade();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(event) = rx.recv().await {
            let alive = handle
                .update(cx, |_, _, cx| weak.update(cx, |w, cx| w.on_editor_event(event, cx)).is_ok())
                .unwrap_or(false);
            if !alive {
                break;
            }
        }
    })
    .detach();
    Some(WindowEntry {
        handle,
        view,
        native: native_handle,
        visible,
    })
}

/// 编辑态的失焦退出判定：窗口激活过才在失焦时退出编辑，避免进入编辑瞬间的激活抖动误退出。
#[derive(Debug, Clone, Copy, Default)]
struct EditBlurGuard {
    armed: bool,
}

impl EditBlurGuard {
    /// 进入编辑；`window_active` 是窗口此刻是否已是 key。用户点耳标 / 卡片时，NonactivatingPanel
    /// 在 mouseDown 就成了 key，之后不会再收到「变为 active」的通知，必须当场就绪，否则失焦永远不退出编辑。
    fn enter(&mut self, window_active: bool) {
        self.armed = window_active;
    }

    /// 窗口激活状态变化；返回 true 表示该排队复核并退出编辑。
    fn on_activation(&mut self, editing: bool, active: bool) -> bool {
        if active {
            if editing {
                self.armed = true;
            }
            return false;
        }
        editing && self.armed
    }

    fn armed(self) -> bool {
        self.armed
    }

    fn reset(&mut self) {
        self.armed = false;
    }
}

/// 单个便签窗口内的拖拽起点状态。
#[derive(Clone, Copy)]
struct DragSession {
    start_mouse_tl: (f64, f64),
    start_frame_tl: Frame,
    last_frame_tl: Frame,
    started_docked: bool,
    active: bool,
    polling: bool,
}

/// 拖右下角（贴右边时是左下角）把手改大小。
#[derive(Clone, Copy)]
struct ResizeSession {
    start_mouse_tl: (f64, f64),
    start_frame_tl: Frame,
    last_frame_tl: Frame,
    /// 把手在左下角：右边缘固定，往左拉变宽。
    anchor_right: bool,
    polling: bool,
}

/// 由把手的指针位移算出新窗口 Frame：尺寸夹在 [最小, 本屏最大]，固定的那条边不动。
fn resize_frame(start: Frame, dx: f64, dy: f64, anchor_right: bool, visible: Frame) -> Frame {
    let raw_w = if anchor_right {
        start.w - dx
    } else {
        start.w + dx
    };
    let (w, h) = clamp_resize(raw_w, start.h + dy, visible);
    let x = if anchor_right {
        start.x + start.w - w
    } else {
        start.x
    };
    Frame {
        x: x.round(),
        y: start.y,
        w,
        h,
    }
}

/// 单个便签窗口视图。
pub struct NoteWindow {
    id: String,
    text: String,
    docked: bool,
    dock_edge: Option<Edge>,
    expanded: bool,
    /// 停靠卡片正在收回耳标：过渡播完前仍画卡片（见 `settle_collapsed`）。
    collapsing: bool,
    visible: bool,
    editing: bool,
    blur_guard: EditBlurGuard,
    hovered: bool,
    drag: Option<DragSession>,
    resize: Option<ResizeSession>,
    snap_preview: Option<Edge>,
    /// 正文的原生所见即所得编辑器（窗口建好后挂上；挂不上时卡片只显示纯文本）。
    editor: Option<RichEditor>,
    /// 这次编辑开始时的正文，退出编辑时比对，决定要不要记 `note_markdown_used`。
    session_start_text: Option<String>,
    focus: FocusHandle,
    hover_task: Option<Task<()>>,
    unhover_task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl NoteWindow {
    fn new(
        note: Note,
        docked: bool,
        dock_edge: Option<Edge>,
        expanded: bool,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let id_for_blur = note.id.clone();
        let subs = vec![
            cx.observe_window_activation(window, move |this, window, cx| {
                let editing = this.editing;
                if this.blur_guard.on_activation(editing, window.is_window_active()) {
                    let id = id_for_blur.clone();
                    // 给窗口切换留 80ms 缓冲，避免激活瞬间偶发抖动导致立即退出编辑。
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.editing && this.blur_guard.armed() && !window.is_window_active()
                            {
                                cx.defer(move |cx| {
                                    finish_edit_window(&id, EditEndMode::EndSessionNoReturn, cx);
                                });
                            }
                        });
                    })
                    .detach();
                }
            }),
        ];

        Self {
            id: note.id,
            text: note.text,
            docked,
            dock_edge,
            expanded,
            collapsing: false,
            visible,
            editing: false,
            blur_guard: EditBlurGuard::default(),
            hovered: false,
            drag: None,
            resize: None,
            snap_preview: None,
            editor: None,
            session_start_text: None,
            focus,
            hover_task: None,
            unhover_task: None,
            save_task: None,
            _subs: subs,
        }
    }

    fn sync_state(
        &mut self,
        note: &Note,
        docked: bool,
        dock_edge: Option<Edge>,
        expanded: bool,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self.docked != docked
            || self.dock_edge != dock_edge
            || self.expanded != expanded
            || self.visible != visible
            || self.text != note.text;
        if self.expanded && !expanded {
            self.collapsing = docked && visible && !offscreen();
        } else if expanded || !visible {
            self.collapsing = false;
        }
        self.docked = docked;
        self.dock_edge = dock_edge;
        self.expanded = expanded;
        self.visible = visible;
        if !visible {
            self.hovered = false;
            self.hover_task = None;
            self.unhover_task = None;
        }
        if self.text != note.text {
            self.text = note.text.clone();
            if let Some(editor) = &self.editor {
                editor.set_text(&self.text);
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// 正在拖动或改大小：悬停收起、布局同步都要让开，不然指针一出卡片就被收回耳标。
    fn pointer_busy(&self) -> bool {
        self.drag.is_some() || self.resize.is_some()
    }

    fn schedule_debounced_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            cx.update(flush_dirty_save);
        }));
    }

    fn enter_edit_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing {
            self.focus_editor(window, cx);
            return;
        }
        self.hover_task = None;
        self.unhover_task = None;
        self.editing = true;
        self.session_start_text = Some(self.text.clone());
        // 点正文进来的：AppKit 已经把光标落在点的位置，保留它；从耳标 / Scope 进来的放到末尾。
        let clicked_into_text = self.editor.as_ref().is_some_and(RichEditor::is_first_responder);
        if let Some(editor) = &self.editor {
            editor.set_text(&self.text);
        }
        if let Some(handle) = NoteFrameHandle::of(window) {
            handle.set_editing(true);
        }
        self.blur_guard.enter(window.is_window_active());
        if let Some(editor) = &self.editor {
            editor.set_editing(true, !clicked_into_text);
        }
        cx.notify();
    }

    fn focus_editor(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.set_editing(true, false);
        }
    }

    /// 原生编辑器发回的事件（打字、点正文、Esc、点链接）。
    fn on_editor_event(&mut self, event: EditorEvent, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed(value) => {
                if value != self.text {
                    self.text = value.clone();
                    update_note_text(&self.id, value, cx);
                    self.schedule_debounced_save(cx);
                    cx.notify();
                }
            }
            EditorEvent::BeginEdit => {
                let id = self.id.clone();
                cx.defer(move |cx| begin_edit(&id, cx));
            }
            EditorEvent::Escape => {
                if self.editing {
                    let id = self.id.clone();
                    cx.defer(move |cx| finish_edit_window(&id, EditEndMode::EndSessionReturnFocus, cx));
                }
            }
            EditorEvent::OpenUrl(url) => {
                if crate::effects::dry("open", &url).is_none() {
                    cx.open_url(&url);
                }
            }
        }
    }

    fn leave_edit_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit_mode_inner(window, cx, true);
    }

    fn leave_edit_mode_for_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_edit_mode_inner(window, cx, false);
    }

    fn leave_edit_mode_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        interactive: bool,
    ) {
        if !self.editing {
            return;
        }
        self.editing = false;
        self.blur_guard.reset();
        self.save_task = None;
        // 先退出原生编辑（会把没上屏的组字收尾），再读最终正文。
        let value = match &self.editor {
            Some(editor) => {
                editor.set_editing(false, false);
                editor.text()
            }
            None => self.text.clone(),
        };
        if value != self.text {
            self.text = value.clone();
            update_note_text(&self.id, value, cx);
        }
        if self.session_start_text.take().is_some_and(|start| start != self.text) {
            let kinds = markdown::used_kinds(&self.text);
            if !kinds.is_empty() {
                telemetry::note_markdown_used(&kinds);
            }
        }
        if let Some(handle) = NoteFrameHandle::of(window) {
            handle.set_editing(false);
        }
        if !interactive {
            return;
        }
        self.focus.focus(window, cx);
        // 停靠便签退出编辑后，若鼠标不在其上，直接把悬停标记也收掉。
        if self.docked && !self.mouse_inside_window(window) {
            self.hovered = false;
            let id = self.id.clone();
            cx.defer(move |cx| clear_hovered_dock(&id, cx));
        }
        cx.notify();
    }

    fn mouse_inside_window(&self, window: &Window) -> bool {
        let Some(frame) = NoteFrameHandle::of(window).and_then(|h| h.frame_tl()) else {
            return false;
        };
        let Some((mx, my)) = mouse_location_tl() else {
            return false;
        };
        mx >= frame.x - 2.0
            && mx <= frame.x + frame.w + 2.0
            && my >= frame.y - 2.0
            && my <= frame.y + frame.h + 2.0
    }

    fn on_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.visible {
            self.hovered = false;
            self.hover_task = None;
            self.unhover_task = None;
            return;
        }
        self.hovered = *hovered;
        if *hovered {
            self.unhover_task = None;
            if self.docked && !self.expanded && !self.editing && !self.pointer_busy() {
                let id = self.id.clone();
                let window_handle = window.window_handle();
                self.hover_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
                    cx.background_executor().timer(HOVER_OPEN_DELAY).await;
                    let still_hovered = window_handle
                        .update(cx, |_, window, cx| {
                            this.read_with(cx, |w, _| {
                                w.visible && w.hovered && w.mouse_inside_window(window)
                            })
                            .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if still_hovered {
                        cx.update(|cx| set_hovered_dock(Some(id), cx));
                    }
                }));
            }
        } else {
            self.hover_task = None;
            if self.docked && self.expanded && !self.editing && !self.pointer_busy() {
                let id = self.id.clone();
                let window_handle = window.window_handle();
                self.unhover_task = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
                    cx.background_executor().timer(HOVER_CLOSE_DELAY).await;
                    let should_close = window_handle
                        .update(cx, |_, window, cx| {
                            this.read_with(cx, |w, _| {
                                w.docked
                                    && w.expanded
                                    && !w.editing
                                    && !w.pointer_busy()
                                    && !w.mouse_inside_window(window)
                            })
                            .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if should_close {
                        cx.update(|cx| clear_hovered_dock(&id, cx));
                    }
                }));
            }
        }
        cx.notify();
    }

    fn start_drag(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if offscreen() {
            return;
        }
        if self.editing {
            let id = self.id.clone();
            cx.defer(move |cx| finish_edit_window(&id, EditEndMode::EndSessionNoReturn, cx));
        }
        let Some(handle) = NoteFrameHandle::of(window) else {
            return;
        };
        let Some(frame_tl) = handle.frame_tl() else {
            return;
        };
        let polling = left_mouse_pressed();
        let event_tl = (
            frame_tl.x + f64::from(event.position.x),
            frame_tl.y + f64::from(event.position.y),
        );
        let mouse_tl = if polling {
            mouse_location_tl().unwrap_or(event_tl)
        } else {
            event_tl
        };
        self.drag = Some(DragSession {
            start_mouse_tl: mouse_tl,
            start_frame_tl: frame_tl,
            last_frame_tl: frame_tl,
            started_docked: self.docked,
            active: false,
            polling,
        });
        self.hover_task = None;
        self.unhover_task = None;

        if polling {
            let view = cx.entity().downgrade();
            let window_handle = window.window_handle();
            cx.spawn(async move |_, cx: &mut AsyncApp| {
                loop {
                    cx.background_executor().timer(DRAG_TICK).await;
                    let still_pressed = left_mouse_pressed();
                    let next = window_handle
                        .update(cx, |_, window, cx| {
                            view.update(cx, |w, cx| w.step_drag_poll(still_pressed, window, cx))
                                .ok()
                        })
                        .ok()
                        .flatten();
                    match next {
                        Some(Some((target, resize, radius))) => {
                            if resize {
                                handle.set_frame_tl(target, radius);
                            } else {
                                handle.set_origin_tl(target.x, target.y, target.h);
                            }
                        }
                        Some(None) => {}
                        None => break,
                    }
                    if !still_pressed {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// 从初始或当前指针坐标推进一步拖拽：耳标拖离时切回展开卡片尺寸，并刷新吸边预览。
    fn step_drag_to(
        &mut self,
        cur_mouse: (f64, f64),
        cx: &mut Context<Self>,
    ) -> Option<(Frame, bool)> {
        // 拖离边缘变浮窗时沿用这张便签记住的尺寸。
        let saved_size = cx
            .try_global::<NotesManager>()
            .and_then(|m| m.notes.iter().find(|n| n.id == self.id))
            .and_then(|n| n.size);
        let drag = self.drag.as_mut()?;
        let dx = cur_mouse.0 - drag.start_mouse_tl.0;
        let dy = cur_mouse.1 - drag.start_mouse_tl.1;
        if !drag.active && (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD {
            return None;
        }
        let mut resize = false;
        if !drag.active {
            drag.active = true;
            if drag.started_docked && !self.expanded {
                let screens = current_screens();
                let visible = screen_for_frame(&screens, drag.start_frame_tl)
                    .map(|s| s.visible)
                    .unwrap_or(Frame {
                        x: 0.0,
                        y: 37.0,
                        w: 1440.0,
                        h: 863.0,
                    });
                let (cw, ch) = card_size(saved_size, visible);
                drag.start_frame_tl = Frame {
                    x: (cur_mouse.0 - cw / 2.0).round(),
                    y: (cur_mouse.1 - 14.0).round(),
                    w: cw,
                    h: ch,
                };
                drag.start_mouse_tl = cur_mouse;
                self.expanded = true;
                resize = true;
            }
        }
        let cur_frame = Frame {
            x: (drag.start_frame_tl.x + (cur_mouse.0 - drag.start_mouse_tl.0)).round(),
            y: (drag.start_frame_tl.y + (cur_mouse.1 - drag.start_mouse_tl.1)).round(),
            w: drag.start_frame_tl.w,
            h: drag.start_frame_tl.h,
        };
        drag.last_frame_tl = cur_frame;
        let screens = current_screens();
        let preview = screen_for_frame(&screens, cur_frame)
            .and_then(|s| store::snap_edge(cur_frame, s.visible, SNAP_THRESHOLD));
        if self.snap_preview != preview {
            self.snap_preview = preview;
            cx.notify();
        }
        Some((cur_frame, resize))
    }

    fn step_drag_poll(
        &mut self,
        still_pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Frame, bool, f64)> {
        self.drag.as_ref()?;
        if !still_pressed {
            self.finish_drag(window, cx);
            return None;
        }
        let cur_mouse = mouse_location_tl()?;
        let (cur_frame, resize) = self.step_drag_to(cur_mouse, cx)?;
        Some((cur_frame, resize, CARD_CORNER_RADIUS))
    }

    fn advance_pointer_drag(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag.as_ref().is_none_or(|d| d.polling) {
            return;
        }
        let Some(cur_frame) = NoteFrameHandle::of(window).and_then(|h| h.frame_tl()) else {
            return;
        };
        let cur_mouse = (
            cur_frame.x + f64::from(pos.x),
            cur_frame.y + f64::from(pos.y),
        );
        let Some((target, resize)) = self.step_drag_to(cur_mouse, cx) else {
            return;
        };
        if let Some(handle) = NoteFrameHandle::of(window) {
            cx.spawn(async move |_, _| {
                if resize {
                    handle.set_frame_tl(target, CARD_CORNER_RADIUS);
                } else {
                    handle.set_origin_tl(target.x, target.y, target.h);
                }
            })
            .detach();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.advance_pointer_drag(event.position, window, cx);
        self.advance_pointer_resize(event.position, window, cx);
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.resize.as_ref().is_some_and(|r| !r.polling) {
            self.advance_pointer_resize(event.position, window, cx);
            self.finish_resize(cx);
        }
        if self.drag.as_ref().is_some_and(|d| !d.polling) {
            self.advance_pointer_drag(event.position, window, cx);
            self.finish_drag(window, cx);
        }
    }

    fn on_mouse_up_out(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.resize.as_ref().is_some_and(|r| !r.polling) {
            self.advance_pointer_resize(event.position, window, cx);
            self.finish_resize(cx);
        }
        if self.drag.as_ref().is_some_and(|d| !d.polling) {
            self.advance_pointer_drag(event.position, window, cx);
            self.finish_drag(window, cx);
        }
    }

    fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.snap_preview = None;
        if !drag.active {
            // 轻点未拖动：如果是折起耳标，立即展开并进入编辑。
            if drag.started_docked && !self.expanded {
                let id = self.id.clone();
                cx.defer(move |cx| {
                    set_hovered_dock(Some(id.clone()), cx);
                    begin_edit(&id, cx);
                });
            }
            cx.notify();
            return;
        }
        let frame_tl = if offscreen() || !drag.polling {
            drag.last_frame_tl
        } else {
            NoteFrameHandle::of(window)
                .and_then(|h| h.frame_tl())
                .unwrap_or(drag.last_frame_tl)
        };
        let id = self.id.clone();
        cx.defer(move |cx| commit_drop(&id, frame_tl, cx));
        cx.notify();
    }

    fn start_resize(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let Some(handle) = NoteFrameHandle::of(window) else {
            return;
        };
        let Some(frame_tl) = handle.frame_tl() else {
            return;
        };
        let polling = !offscreen() && left_mouse_pressed();
        let event_tl = (
            frame_tl.x + f64::from(event.position.x),
            frame_tl.y + f64::from(event.position.y),
        );
        let start_mouse_tl = if polling {
            mouse_location_tl().unwrap_or(event_tl)
        } else {
            event_tl
        };
        self.resize = Some(ResizeSession {
            start_mouse_tl,
            start_frame_tl: frame_tl,
            last_frame_tl: frame_tl,
            anchor_right: self.grip_on_left(),
            polling,
        });
        self.hover_task = None;
        self.unhover_task = None;
        cx.notify();
        if !polling {
            return;
        }
        let view = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(DRAG_TICK).await;
                let still_pressed = left_mouse_pressed();
                let next = window_handle
                    .update(cx, |_, _, cx| {
                        view.update(cx, |w, cx| {
                            if !still_pressed {
                                w.finish_resize(cx);
                                return None;
                            }
                            let mouse = mouse_location_tl()?;
                            w.step_resize_to(mouse, cx)
                        })
                        .ok()
                        .flatten()
                    })
                    .ok()
                    .flatten();
                if let Some(frame) = next {
                    handle.set_frame_tl(frame, CARD_CORNER_RADIUS);
                }
                if !still_pressed {
                    break;
                }
            }
        })
        .detach();
    }

    /// 贴右边的卡片把手放在左下角（右边贴着屏幕，只能往左拉）。
    fn grip_on_left(&self) -> bool {
        self.docked && self.dock_edge == Some(Edge::Right)
    }

    fn step_resize_to(&mut self, mouse: (f64, f64), cx: &mut Context<Self>) -> Option<Frame> {
        let session = self.resize.as_mut()?;
        let visible =
            screen_for_frame(&current_screens(), session.start_frame_tl).map(|s| s.visible)?;
        let frame = resize_frame(
            session.start_frame_tl,
            mouse.0 - session.start_mouse_tl.0,
            mouse.1 - session.start_mouse_tl.1,
            session.anchor_right,
            visible,
        );
        if frame == session.last_frame_tl {
            return None;
        }
        session.last_frame_tl = frame;
        cx.notify();
        Some(frame)
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.resize.take() else {
            return;
        };
        cx.notify();
        let frame = session.last_frame_tl;
        if frame == session.start_frame_tl {
            return;
        }
        let id = self.id.clone();
        cx.defer(move |cx| commit_resize(&id, frame, cx));
    }

    fn advance_pointer_resize(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.resize.as_ref().is_none_or(|r| r.polling) {
            return;
        }
        let Some(handle) = NoteFrameHandle::of(window) else {
            return;
        };
        let Some(cur) = handle.frame_tl() else {
            return;
        };
        let mouse = (cur.x + f64::from(pos.x), cur.y + f64::from(pos.y));
        if let Some(frame) = self.step_resize_to(mouse, cx) {
            cx.spawn(async move |_, _| handle.set_frame_tl(frame, CARD_CORNER_RADIUS))
                .detach();
        }
    }

    /// 编辑时按键都进原生编辑器（Esc 走 [`EditorEvent::Escape`]）；这里兜底 GPUI 视图仍拿着焦点的情况。
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        if key == "escape" && !mods.modified() {
            // 中文输入法还在组字时，把 Esc 留给输入法消候选词。
            if self.editor.as_ref().is_some_and(RichEditor::has_marked_text) {
                return;
            }
            cx.stop_propagation();
            let id = self.id.clone();
            cx.defer(move |cx| finish_edit_window(&id, EditEndMode::EndSessionReturnFocus, cx));
        }
    }
}

fn commit_drop(id: &str, dropped_frame: Frame, cx: &mut App) {
    let screens = current_screens();
    let Some(screen) = screen_for_frame(&screens, dropped_frame) else {
        return;
    };
    let snapped = store::snap_edge(dropped_frame, screen.visible, SNAP_THRESHOLD);
    let mut docked_now = false;
    {
        let mgr = cx.global_mut::<NotesManager>();
        let order = snapped
            .map(|edge| store::next_order(&mgr.notes, edge, &screen.uuid))
            .unwrap_or(0);
        if let Some(note) = mgr.notes.iter_mut().find(|n| n.id == id) {
            note.size = Some((
                dropped_frame.w.max(super::screen::MIN_CARD_W),
                dropped_frame.h.max(super::screen::MIN_CARD_H),
            ));
            note.updated_at = now_unix_secs();
            note.placement = match snapped {
                Some(edge) => {
                    docked_now = true;
                    Placement::Docked {
                        edge,
                        display: screen.uuid.clone(),
                        order,
                    }
                }
                None => Placement::Floating {
                    frame: clamp_floating(dropped_frame, screen.visible),
                },
            };
        }
        if mgr.hovered_dock_id.as_deref() == Some(id) {
            mgr.hovered_dock_id = None;
        }
        mgr.dirty_save = true;
        set_snapshot(&mgr.notes);
    }
    flush_dirty_save(cx);
    if docked_now {
        telemetry::note(NoteEvent::Docked);
    }
    sync_all_windows(cx);
}

/// 松开缩放把手：每张便签各记各的尺寸（贴边展开和浮窗共用），浮窗同时更新 Frame。
fn commit_resize(id: &str, frame: Frame, cx: &mut App) {
    let screens = current_screens();
    let Some(screen) = screen_for_frame(&screens, frame) else {
        return;
    };
    let size = apply_resize(
        &mut cx.global_mut::<NotesManager>().notes,
        id,
        frame,
        screen.visible,
    );
    let Some((w, _)) = size else {
        return;
    };
    {
        let mgr = cx.global_mut::<NotesManager>();
        mgr.dirty_save = true;
        set_snapshot(&mgr.notes);
    }
    flush_dirty_save(cx);
    telemetry::note_resized(w);
    sync_all_windows(cx);
}

/// 把缩放结果写进便签：尺寸按本屏上下限夹好后存进 `size`；浮窗的位置尺寸也一起更新。
fn apply_resize(notes: &mut [Note], id: &str, frame: Frame, visible: Frame) -> Option<(f64, f64)> {
    let note = notes.iter_mut().find(|n| n.id == id)?;
    let (w, h) = clamp_resize(frame.w, frame.h, visible);
    note.size = Some((w, h));
    if let Placement::Floating { frame: saved } = &mut note.placement {
        *saved = clamp_floating(Frame { w, h, ..frame }, visible);
    }
    note.updated_at = now_unix_secs();
    Some((w, h))
}

/// 首个去掉 Markdown 标记后仍非空的行（`## 标题`、`- [ ] 买菜` 不能把 `#`、`[` 显示出来）。
fn first_plain_line(text: &str) -> String {
    text.lines()
        .map(markdown::plain_line)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// 卡片微缩标题栏摘要（取首行非空文字，截断至 24 个字符）。
pub fn summary_title(text: &str) -> String {
    let first = first_plain_line(text);
    let first = first.as_str();
    if first.is_empty() {
        return tr("便签", "Note").to_string();
    }
    match first.char_indices().nth(24) {
        Some((cut, _)) => format!("{}…", &first[..cut]),
        None => first.to_string(),
    }
}

/// 书签耳标上的竖排短字（最多 2~3 字，避免在小高度压缩下溢出）。
pub fn tab_chars(text: &str) -> Vec<String> {
    let first = first_plain_line(text);
    let first = if first.is_empty() { tr("便签", "Note") } else { first.as_str() };
    first
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .take(3)
        .map(|ch| ch.to_string())
        .collect()
}

fn editor_colors(pal: &Palette) -> Colors {
    let rgba = |c: Hsla| {
        let c = Rgba::from(c);
        [f64::from(c.r), f64::from(c.g), f64::from(c.b), f64::from(c.a)]
    };
    Colors {
        fg: rgba(pal.fg),
        muted: rgba(pal.muted),
        accent: rgba(pal.accent),
        code_bg: rgba(pal.key_bg),
    }
}

/// 缩放把手：右下角三角形排布的六个小点（贴右边时镜像到左下角）。
fn grip_glyph(mirrored: bool, color: Hsla) -> impl IntoElement {
    const DOTS: [(f32, f32); 6] = [(2., 0.), (1., 1.), (2., 1.), (0., 2.), (1., 2.), (2., 2.)];
    div()
        .relative()
        .size(px(10.))
        .children(DOTS.iter().map(move |&(col, row)| {
            let col = if mirrored { 2. - col } else { col };
            div()
                .absolute()
                .left(px(col * 4.))
                .top(px(row * 4.))
                .size(px(2.))
                .rounded_full()
                .bg(color)
        }))
}

impl Render for NoteWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::settings::sync_component_theme(window, cx);
        let pal = style::palette(window);
        let id = self.id.clone();

        let card = !(self.docked && !self.expanded && !self.collapsing);
        self.layout_editor(card, &pal, window);
        if !card {
            return self.render_tab(&pal, cx);
        }
        self.render_card(id, &pal, window, cx)
    }
}

impl NoteWindow {
    /// 每帧把原生编辑器摆到卡片正文区（耳标态隐藏），顺带同步亮 / 暗色。
    fn layout_editor(&self, card: bool, pal: &Palette, window: &Window) {
        let Some(editor) = &self.editor else {
            return;
        };
        editor.set_colors(editor_colors(pal));
        let size = window.viewport_size();
        let (w, h) = (f64::from(size.width), f64::from(size.height));
        // 耳标 ↔ 卡片过渡的前几帧窗口还很窄，这时露出编辑器会把字挤成一列，先不显示；
        // 收回耳标的过渡中窗口从大往小缩，正文跟着重排会闪，直接收起编辑器只留卡片外框。
        let body = (card && !self.collapsing && w >= MIN_EDITOR_W).then_some((
            BODY_PAD_X,
            BODY_TOP,
            w - BODY_PAD_X * 2.0,
            h - BODY_TOP - BODY_PAD_BOTTOM,
        ));
        editor.layout(body, h);
    }

    fn render_tab(&mut self, pal: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let accent = style::tint(crate::provider::Tint::Orange);
        let strip_color = if self.hovered { pal.accent } else { accent };
        let chars = tab_chars(&self.text);
        let right_edge = self.dock_edge != Some(Edge::Left);

        let strip = div()
            .flex_none()
            .w(px(3.5))
            .h_full()
            .bg(strip_color);
        let label = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .children(chars.into_iter().map(|ch| {
                div()
                    .text_size(px(10.5))
                    .line_height(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if self.hovered { pal.fg } else { pal.muted })
                    .child(ch)
            }));

        let tab = div()
            .id(SharedString::from(format!("note-tab-{}", self.id)))
            .size_full()
            .flex()
            .overflow_hidden()
            .rounded(px(TAB_CORNER_RADIUS as f32))
            .bg(pal.panel)
            .border_1()
            .border_color(if self.hovered {
                pal.accent.opacity(0.65)
            } else {
                pal.separator
            })
            .cursor(CursorStyle::PointingHand)
            .on_hover(cx.listener(Self::on_hover))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_drag))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up_out));
        if right_edge {
            tab.child(label).child(strip).into_any_element()
        } else {
            tab.child(strip).child(label).into_any_element()
        }
    }

    fn render_card(
        &mut self,
        id: String,
        pal: &Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dot_color = if self.docked {
            pal.accent
        } else {
            style::tint(crate::provider::Tint::Orange)
        };
        let title = summary_title(&self.text);

        let header = div()
            .id(SharedString::from(format!("note-header-{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(10.))
            .border_b_1()
            .border_color(pal.separator.opacity(0.75))
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_drag))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(dot_color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.fg.opacity(0.88))
                    .truncate()
                    .child(title),
            )
            .when(self.editing, |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(pal.accent.opacity(0.15))
                        .text_size(px(10.))
                        .text_color(pal.accent)
                        .child(tr("编辑中", "Editing")),
                )
            })
            .when(save_failed(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(pal.danger.opacity(0.15))
                        .text_size(px(10.))
                        .text_color(pal.danger)
                        .child(tr("未保存", "Not saved")),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("note-close-{id}")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .rounded(px(5.))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|el| el.bg(pal.key_bg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        // 防止关闭按钮按下触发标题栏拖拽。
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let id = id.clone();
                        cx.defer(move |cx| archive_note(&id, cx));
                    }))
                    .child(
                        gpui_kit::component::Icon::empty()
                            .path("icons/x.svg")
                            .text_color(pal.muted)
                            .size(px(11.)),
                    ),
            );

        // 正文由原生编辑器画在 body 区上方（见 `layout_editor`）；这里只画空便签的占位提示，
        // 以及原生编辑器挂不上时的纯文本兜底。
        let empty = self.text.trim().is_empty();
        let body_text = if empty {
            Some(if self.editing {
                tr("写点什么…（支持 Markdown，Esc 完成）", "Write something… (Markdown, Esc to finish)")
                    .to_string()
            } else {
                tr("点击输入便签内容…", "Click to write a note…").to_string()
            })
        } else if self.editor.is_none() {
            Some(self.text.clone())
        } else {
            None
        };
        let body = div()
            .id(SharedString::from(format!("note-body-{}", self.id)))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(BODY_PAD_X as f32))
            .pt(px((BODY_TOP - HEADER_H) as f32))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                let id = this.id.clone();
                cx.defer(move |cx| begin_edit(&id, cx));
            }))
            .children(body_text.map(|text| {
                div()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .text_color(if empty { pal.muted } else { pal.fg })
                    .whitespace_normal()
                    .child(text)
            }))
            .into_any_element();

        let grip_on_left = self.grip_on_left();
        let resizing = self.resize.map(|r| r.last_frame_tl);
        let show_grip = (self.hovered || self.editing || resizing.is_some()) && !self.collapsing;
        let grip = div()
            .id(SharedString::from(format!("note-grip-{}", self.id)))
            .absolute()
            .bottom_0()
            .size(px(16.))
            .flex()
            .items_end()
            .p(px(3.))
            .when(grip_on_left, |el| el.left_0().justify_start())
            .when(!grip_on_left, |el| el.right_0().justify_end())
            .cursor(if grip_on_left {
                CursorStyle::ResizeUpRightDownLeft
            } else {
                CursorStyle::ResizeUpLeftDownRight
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_resize))
            .child(grip_glyph(
                grip_on_left,
                pal.muted.opacity(if show_grip { 0.9 } else { 0.0 }),
            ));
        let size_badge = resizing.map(|frame| {
            div()
                .absolute()
                .bottom(px(6.))
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(pal.accent)
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(pal.accent_fg)
                .when(grip_on_left, |el| el.left(px(20.)))
                .when(!grip_on_left, |el| el.right(px(20.)))
                .child(format!("{:.0} × {:.0}", frame.w, frame.h))
        });

        let mut card = div()
            .id(SharedString::from(format!("note-card-{}", self.id)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(CARD_CORNER_RADIUS as f32))
            .bg(pal.panel)
            .border_1()
            .border_color(if self.editing {
                pal.accent
            } else {
                pal.separator
            })
            .track_focus(&self.focus)
            .on_hover(cx.listener(Self::on_hover))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up_out))
            .child(header)
            .child(body)
            .child(grip)
            .children(size_badge);

        if let Some(edge) = self.snap_preview {
            let indicator = div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(3.))
                .bg(pal.accent)
                .when(edge == Edge::Left, |el| el.left_0())
                .when(edge == Edge::Right, |el| el.right_0());
            card = card.child(indicator);
        }

        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // gpui_kit::* 里也有 `#[test]` 宏，显式引标准库 test。
    use core::prelude::v1::test;

    use super::*;

    fn sample_screens() -> Vec<DisplayInfo> {
        vec![
            DisplayInfo {
                id: 1,
                uuid: "main".into(),
                frame: Frame {
                    x: 0.0,
                    y: 0.0,
                    w: 1512.0,
                    h: 982.0,
                },
                visible: Frame {
                    x: 0.0,
                    y: 37.0,
                    w: 1512.0,
                    h: 880.0,
                },
            },
            DisplayInfo {
                id: 2,
                uuid: "side".into(),
                frame: Frame {
                    x: 1512.0,
                    y: 0.0,
                    w: 1920.0,
                    h: 1080.0,
                },
                visible: Frame {
                    x: 1512.0,
                    y: 25.0,
                    w: 1920.0,
                    h: 1055.0,
                },
            },
        ]
    }

    #[test]
    fn resize_from_grip_keeps_the_fixed_edge_and_respects_limits() {
        let visible = sample_screens()[0].visible; // 1512×880 → 上限 640×660
        let start = Frame {
            x: 400.0,
            y: 200.0,
            w: 280.0,
            h: 200.0,
        };
        // 浮窗 / 贴左边：右下角把手，左上角不动。
        let grown = resize_frame(start, 80.0, 60.0, false, visible);
        assert_eq!(
            grown,
            Frame {
                x: 400.0,
                y: 200.0,
                w: 360.0,
                h: 260.0
            }
        );
        // 贴右边：把手在左下角，往左拉变宽，右边缘必须仍贴着原位置（贴屏那侧不能被拖离）。
        let left = resize_frame(start, -80.0, 60.0, true, visible);
        assert_eq!(left.x + left.w, start.x + start.w);
        assert_eq!(left.w, 360.0);
        // 拉过头停在上限，缩过头停在下限，固定边仍不动。
        let huge = resize_frame(start, -2000.0, 2000.0, true, visible);
        assert_eq!((huge.w, huge.h), (640.0, 660.0));
        assert_eq!(huge.x + huge.w, start.x + start.w);
        let tiny = resize_frame(start, -500.0, -500.0, false, visible);
        assert_eq!(
            (tiny.w, tiny.h),
            (
                super::super::screen::MIN_CARD_W,
                super::super::screen::MIN_CARD_H
            )
        );
        assert_eq!((tiny.x, tiny.y), (start.x, start.y));
    }

    #[test]
    fn resized_size_survives_restart_for_docked_and_floating_notes() {
        // 「改过的尺寸要记住」：写进 notes.json 再读回来，贴边展开和浮窗都用这个尺寸。
        let screens = sample_screens();
        let visible = screens[0].visible;
        let mut notes = vec![
            store::new_note(
                "贴边",
                1,
                Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: 0,
                },
            ),
            store::new_note(
                "浮窗",
                2,
                Placement::Floating {
                    frame: Frame {
                        x: 300.0,
                        y: 300.0,
                        w: 280.0,
                        h: 200.0,
                    },
                },
            ),
        ];
        let (docked_id, floating_id) = (notes[0].id.clone(), notes[1].id.clone());
        let docked_frame = Frame {
            x: 1100.0,
            y: 300.0,
            w: 412.0,
            h: 330.0,
        };
        assert_eq!(
            apply_resize(&mut notes, &docked_id, docked_frame, visible),
            Some((412.0, 330.0))
        );
        // 超过上限的结果按上限存，不会存下一个下次打开就越界的尺寸。
        let floating_frame = Frame {
            x: 300.0,
            y: 300.0,
            w: 900.0,
            h: 900.0,
        };
        assert_eq!(
            apply_resize(&mut notes, &floating_id, floating_frame, visible),
            Some((640.0, 660.0))
        );
        assert_eq!(
            apply_resize(&mut notes, "missing", docked_frame, visible),
            None
        );

        let dir = std::env::temp_dir().join(format!("helmp-notes-resize-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.json");
        store::save_to(&file, &notes).unwrap();
        let restored = store::load_from(&file).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        let plans = plan_windows(&restored, &screens, false, Some(&docked_id), None);
        let docked = plans.iter().find(|p| p.id == docked_id).unwrap();
        assert_eq!((docked.frame.w, docked.frame.h), (412.0, 330.0));
        let floating = plans.iter().find(|p| p.id == floating_id).unwrap();
        assert_eq!((floating.frame.w, floating.frame.h), (640.0, 660.0));
    }

    #[test]
    fn summary_and_tab_chars_extract_first_non_empty_line() {
        // 首行空行或缩进不能让耳标和标题变成空白。
        assert_eq!(summary_title("\n  发版检查\n第二行"), "发版检查");
        assert_eq!(tab_chars("\n  发版检查\n第二行"), ["发", "版", "检"]);
        assert_eq!(summary_title("   \n"), "便签");
        // Markdown 标记不能出现在耳标和标题上。
        assert_eq!(summary_title("## 发版检查\n- [ ] a"), "发版检查");
        assert_eq!(tab_chars("- [x] **买菜**"), ["买", "菜"]);
    }

    #[test]
    fn plan_windows_hides_archived_and_merges_missing_display_to_primary() {
        // 已归档便签不出桌面窗；拔掉外接屏时原外接屏同侧便签回主屏同侧队列且不重叠。
        let screens = vec![sample_screens().remove(0)];
        let notes = vec![
            Note {
                id: "n1".into(),
                text: "主屏".into(),
                created_at: 1,
                updated_at: 1,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: 0,
                },
                size: None,
            },
            Note {
                id: "n2".into(),
                text: "原副屏".into(),
                created_at: 2,
                updated_at: 2,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "missing-uuid".into(),
                    order: 1,
                },
                size: None,
            },
            Note {
                id: "n3".into(),
                text: "已归档".into(),
                created_at: 3,
                updated_at: 3,
                placement: Placement::Archived,
                size: None,
            },
        ];
        let planned = plan_windows(&notes, &screens, false, None, None);
        assert_eq!(planned.len(), 2);
        assert!(planned.iter().all(|p| p.visible));
        assert!(planned[1].frame.y >= planned[0].frame.y + planned[0].frame.h);
        assert_eq!(planned[0].frame.x, 1512.0 - TAB_W);
        assert_eq!(planned[1].frame.x, 1512.0 - TAB_W);
    }

    #[test]
    fn hovering_one_docked_note_expands_only_that_note() {
        // 悬停某张耳标只展开这一张，同列其他便签必须保持 24pt 窄耳标不展开。
        let screens = sample_screens();
        let notes = vec![
            Note {
                id: "a".into(),
                text: "A".into(),
                created_at: 1,
                updated_at: 1,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: 0,
                },
                size: None,
            },
            Note {
                id: "b".into(),
                text: "B".into(),
                created_at: 2,
                updated_at: 2,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: 1,
                },
                size: None,
            },
        ];
        let planned = plan_windows(&notes, &screens, false, Some("b"), None);
        assert!(!planned[0].expanded);
        assert_eq!(planned[0].frame.w, TAB_W);
        assert!(planned[1].expanded);
        assert!(planned[1].frame.w > 200.0);
        assert!(planned[1].order_front);
    }

    #[test]
    fn expanded_card_never_covers_other_tabs_in_its_column() {
        // CARM-143：多张耳标时打开一张会盖住其他的。悬停或编辑任意一张时，同列其余耳标都要让开；
        // 收起后回到原位。编辑中的优先于悬停的（两者不同时只让编辑那张展开的位置）。
        let screens = sample_screens();
        let notes: Vec<Note> = (0..6)
            .map(|i| {
                store::new_note(
                    "便签",
                    i,
                    Placement::Docked { edge: Edge::Right, display: "main".into(), order: i as u32 },
                )
            })
            .collect();
        let rest = plan_windows(&notes, &screens, false, None, None);
        for open in &notes {
            for (hovered, editing) in [(Some(open.id.as_str()), None), (None, Some(open.id.as_str()))] {
                let planned = plan_windows(&notes, &screens, false, hovered, editing);
                let card = planned.iter().find(|p| p.id == open.id).unwrap();
                assert!(card.expanded);
                for tab in planned.iter().filter(|p| p.id != open.id && p.visible) {
                    let f = tab.frame;
                    assert!(
                        f.y + f.h <= card.frame.y || f.y >= card.frame.y + card.frame.h,
                        "{f:?} 被 {:?} 盖住",
                        card.frame
                    );
                }
            }
        }
        // 编辑 a 时悬停 f：按编辑那张让位，f 不展开成第二张卡片也不被盖住。
        let both = plan_windows(&notes, &screens, false, Some(&notes[5].id), Some(&notes[0].id));
        assert!(both[0].expanded);
        let collapsed = plan_windows(&notes, &screens, false, None, None);
        assert_eq!(collapsed, rest, "收起后耳标回到原位");
    }

    #[test]
    fn hidden_all_hides_windows_without_losing_positions() {
        let screens = sample_screens();
        let notes = vec![Note {
            id: "a".into(),
            text: "A".into(),
            created_at: 1,
            updated_at: 1,
            placement: Placement::Docked {
                edge: Edge::Left,
                display: "main".into(),
                order: 0,
            },
            size: None,
        }];
        let planned = plan_windows(&notes, &screens, true, None, None);
        assert_eq!(planned.len(), 1);
        assert!(!planned[0].visible);
    }

    #[test]
    fn blur_clears_editing_return_pid_while_note_to_note_transfer_preserves_it() {
        // 失焦结束编辑会话必须清掉归还 PID（避免下次从其他 App 编辑后 Esc 误跳回旧 App）；
        // 只有从一张便签直接切到另一张便签编辑时，才保留首次捕获的外部 App PID。
        let mut mgr = NotesManager::from_notes(Vec::new());

        assert_eq!(mgr.start_edit_session("n1", || 101), Some(101));
        assert_eq!(mgr.editing_return_pid, 101);

        // 便签间转移：退出 n1 但保留归还 PID 101，也不应清理 hand-over。
        assert_eq!(
            mgr.end_edit_session("n1", EditEndMode::TransferToAnotherNote),
            (0, false)
        );
        assert_eq!(mgr.editing_return_pid, 101);
        assert_eq!(mgr.start_edit_session("n2", || 999), None);
        assert_eq!(mgr.editing_return_pid, 101);

        // 失焦结束编辑（切到 App B）：不主动 return_focus，但必须清零 PID 并要求清理 hand-over。
        assert_eq!(
            mgr.end_edit_session("n2", EditEndMode::EndSessionNoReturn),
            (0, true)
        );
        assert_eq!(mgr.editing_id, None);
        assert_eq!(mgr.editing_return_pid, 0);

        // 从 App B 再次 begin_edit：PID 已清零，必须重新捕获 B(202)。
        assert_eq!(mgr.start_edit_session("n1", || 202), Some(202));
        assert_eq!(mgr.editing_return_pid, 202);

        // 按 Esc 结束会话：返回新捕获的 202 并清空 PID 与 hand-over。
        assert_eq!(
            mgr.end_edit_session("n1", EditEndMode::EndSessionReturnFocus),
            (202, true)
        );
        assert_eq!(mgr.editing_id, None);
        assert_eq!(mgr.editing_return_pid, 0);
    }

    #[test]
    fn hidden_overflow_tabs_never_enter_hovered_on_pointer_hit() {
        // 880pt 可见区同侧 25 张停靠便签时第 25 张溢出并隐藏在左上角；
        // 即使鼠标停在那块不可见坐标超过 150ms，也不得触发悬停展开。
        let screens = vec![sample_screens().remove(0)]; // visible.h = 880
        let notes: Vec<Note> = (0..25)
            .map(|i| Note {
                id: format!("n{i}"),
                text: format!("便签 {i}"),
                created_at: i as i64,
                updated_at: i as i64,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: i as u32,
                },
                size: None,
            })
            .collect();

        let planned = plan_windows(&notes, &screens, false, None, None);
        assert_eq!(planned.len(), 25);
        assert!(planned[..24].iter().all(|p| p.visible));
        assert!(!planned[24].visible);

        let candidates: Vec<HoverCandidate> = planned
            .iter()
            .map(|p| HoverCandidate {
                id: p.id.clone(),
                frame: p.frame,
                visible: p.visible,
            })
            .collect();
        let hidden_frame = planned[24].frame;
        let mx = hidden_frame.x + hidden_frame.w / 2.0;
        let my = hidden_frame.y + hidden_frame.h / 2.0;

        let mut mgr = NotesManager::from_notes(notes.clone());
        let t0 = Instant::now();
        assert_eq!(
            mgr.step_dock_hover(mx, my, t0, &candidates),
            (None, None)
        );
        assert_eq!(
            mgr.step_dock_hover(mx, my, t0 + Duration::from_millis(200), &candidates),
            (None, None)
        );
        assert_eq!(mgr.hover_candidate, None);
        assert_eq!(mgr.hovered_dock_id, None);

        // 停在第一张真正可见的耳标上超过 150ms，应该正常进入 hovered。
        let visible_frame = planned[0].frame;
        let vx = visible_frame.x + visible_frame.w / 2.0;
        let vy = visible_frame.y + visible_frame.h / 2.0;
        assert_eq!(
            mgr.step_dock_hover(vx, vy, t0, &candidates),
            (None, None)
        );
        assert_eq!(
            mgr.step_dock_hover(vx, vy, t0 + Duration::from_millis(200), &candidates),
            (None, Some("n0".into()))
        );
    }

    #[test]
    fn runtime_display_changes_replan_missing_screen_and_shrunk_visible_area() {
        // 运行中拔掉外屏或分辨率/可见区缩小时，必须将原外屏停靠便签并入主屏重排、
        // 把超出容量的耳标收起隐藏，并将浮窗约束回新的可见区域。
        let initial_screens = sample_screens();
        let mut notes: Vec<Note> = (0..10)
            .map(|i| Note {
                id: format!("main-{i}"),
                text: format!("M{i}"),
                created_at: i,
                updated_at: i,
                placement: Placement::Docked {
                    edge: Edge::Right,
                    display: "main".into(),
                    order: i as u32,
                },
                size: None,
            })
            .collect();
        notes.push(Note {
            id: "ext-dock".into(),
            text: "外屏停靠".into(),
            created_at: 20,
            updated_at: 20,
            placement: Placement::Docked {
                edge: Edge::Right,
                display: "side".into(),
                order: 100,
            },
            size: None,
        });
        notes.push(Note {
            id: "ext-float".into(),
            text: "外屏浮窗".into(),
            created_at: 21,
            updated_at: 21,
            placement: Placement::Floating {
                frame: Frame {
                    x: 2000.0,
                    y: 400.0,
                    w: 280.0,
                    h: 200.0,
                },
            },
            size: None,
        });

        let initial_plan = plan_windows(&notes, &initial_screens, false, None, None);
        assert!(initial_plan.iter().all(|p| p.visible));
        assert_eq!(
            initial_plan.iter().find(|p| p.id == "ext-dock").unwrap().frame.x,
            1512.0 + 1920.0 - TAB_W
        );

        // 模拟外屏断开且主屏可见区高度缩小为 300pt（仅能容纳 8 张，第 9 张起隐藏）。
        let shrunk_main = vec![DisplayInfo {
            id: 1,
            uuid: "main".into(),
            frame: Frame {
                x: 0.0,
                y: 0.0,
                w: 1280.0,
                h: 400.0,
            },
            visible: Frame {
                x: 0.0,
                y: 30.0,
                w: 1280.0,
                h: 300.0,
            },
        }];
        let replanned = plan_windows(&notes, &shrunk_main, false, None, None);
        let visible_docked: Vec<&PlannedWindow> = replanned
            .iter()
            .filter(|p| p.docked && p.visible)
            .collect();
        assert_eq!(visible_docked.len(), 8);
        for pair in visible_docked.windows(2) {
            assert!(pair[1].frame.y >= pair[0].frame.y + pair[0].frame.h);
        }
        for p in &visible_docked {
            assert_eq!(p.frame.x, 1280.0 - TAB_W);
            assert!(p.frame.y >= 30.0 && p.frame.y + p.frame.h <= 330.0);
        }
        assert!(!replanned.iter().find(|p| p.id == "ext-dock").unwrap().visible);

        let floated = replanned.iter().find(|p| p.id == "ext-float").unwrap();
        assert!(floated.frame.x >= 0.0 && floated.frame.x + floated.frame.w <= 1280.0);
        assert!(floated.frame.y >= 30.0 && floated.frame.y + floated.frame.h <= 330.0);
    }

    #[test]
    fn flush_dirty_writes_debounced_text_and_clears_dirty_flag() {
        // 500ms debounce 尚未触发时立即退出，必须同步结束编辑并写盘；重启重新加载能读到最新内容。
        // 完整经由 main.rs on_app_quit → flush_on_quit → leave_edit_mode_for_quit 的集成回归见 tests/e2e_notes.rs。
        struct TempNotesFile(std::path::PathBuf);
        impl TempNotesFile {
            fn new() -> Self {
                static SEQ: AtomicU64 = AtomicU64::new(0);
                let dir = std::env::temp_dir().join(format!(
                    "helmp-notes-quit-{}-{}",
                    std::process::id(),
                    SEQ.fetch_add(1, Ordering::Relaxed)
                ));
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }
            fn file(&self) -> std::path::PathBuf {
                self.0.join(store::FILE)
            }
        }
        impl Drop for TempNotesFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let dir = TempNotesFile::new();
        let write_blocked = AtomicBool::new(true);
        let initial = store::new_note("草稿 v1", 100, Placement::Archived);
        let note_id = initial.id.clone();
        assert!(
            store::load_recovering_from(&dir.file(), &write_blocked)
                .unwrap()
                .is_empty()
        );
        store::save_checked_to(&dir.file(), &[initial], &write_blocked).unwrap();

        let loaded = store::load_recovering_from(&dir.file(), &write_blocked).unwrap();
        let mut mgr = NotesManager::from_notes(loaded);

        // 模拟输入还在 500ms debounce 期内（dirty_save = true，尚未写盘）。
        assert!(mgr.apply_text_edit(&note_id, "草稿 v2（debounce 中）".into(), false));
        assert!(mgr.dirty_save);
        assert_eq!(store::load_from(&dir.file()).unwrap()[0].text, "草稿 v1");

        // 冲刷未落盘的修改，并清掉 dirty 标记。
        mgr.flush_dirty_with(|notes| {
            store::save_checked_to(&dir.file(), notes, &write_blocked).unwrap();
            true
        });
        assert!(!mgr.dirty_save);

        // 模拟重启应用后从磁盘重新加载，必须读到最新内容。
        let reloaded = store::load_from(&dir.file()).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].text, "草稿 v2（debounce 中）");
    }

    #[test]
    fn typing_does_not_rebuild_the_menu_bar() {
        // 菜单栏只关心「全部隐藏」开关；正文每次变化都递增菜单代数的话，打字时菜单栏会按轮询周期整份重建。
        let note = store::new_note("草稿", 100, Placement::Archived);
        let id = note.id.clone();
        let mut mgr = NotesManager::from_notes(vec![note]);
        let before = menu_generation();
        assert!(mgr.apply_text_edit(&id, "草稿 v2".into(), true));
        assert_eq!(menu_generation(), before);
    }

    #[test]
    fn recovered_disk_notes_join_the_session_without_overwriting_it() {
        // 启动时读不出文件、本场会话从空开始：之后重读成功，磁盘上的旧便签必须并回来，
        // 否则下一次写盘会用「只有新便签」的列表盖掉它们；同一张便签以会话里的版本为准。
        let mut kept = store::new_note("会话里改过", 200, Placement::Archived);
        kept.id = "same".into();
        let fresh = store::new_note("会话里新建", 300, Placement::Archived);
        let mut stale = store::new_note("磁盘旧版本", 100, Placement::Archived);
        stale.id = "same".into();
        let old = store::new_note("磁盘上的旧便签", 50, Placement::Archived);

        let mut notes = vec![kept.clone(), fresh.clone()];
        assert!(merge_recovered(&mut notes, vec![stale, old.clone()]));
        assert_eq!(notes, vec![kept.clone(), fresh.clone(), old.clone()]);
        assert!(!merge_recovered(&mut notes, vec![old]));
        assert_eq!(notes.len(), 3);
    }

    #[test]
    fn failed_save_keeps_dirty_so_quit_flush_retries() {
        // 防抖保存失败（磁盘满、文件被占）后用户没再输入就退出：dirty 被清掉的话，
        // `flush_on_quit` 不会再写，最后一次编辑就丢了。失败必须保留 dirty，成功才清。
        let note = store::new_note("草稿", 100, Placement::Archived);
        let id = note.id.clone();
        let mut mgr = NotesManager::from_notes(vec![note]);
        assert!(mgr.apply_text_edit(&id, "草稿 v2".into(), false));

        mgr.flush_dirty_with(|_| false);
        assert!(mgr.dirty_save);

        let mut saved = None;
        mgr.flush_dirty_with(|notes| {
            saved = notes.first().map(|n| n.text.clone());
            true
        });
        assert!(!mgr.dirty_save);
        assert_eq!(saved.as_deref(), Some("草稿 v2"));
    }

    #[test]
    fn blur_after_typing_ends_edit_when_window_was_already_key() {
        // 用户点耳标或卡片进入编辑时，NonactivatingPanel 在 mouseDown 那一刻就成了 key，
        // 进入编辑后不会再收到「变为 active」的通知。输入完点到别处，失焦必须照样退出编辑：
        // 否则 `editing_id` 一直残留，悬停轮询停掉、卡片保持展开，便签再也收不回边（CARM-142）。
        let mut guard = EditBlurGuard::default();
        guard.enter(true);
        assert!(guard.on_activation(true, false), "已是 key 时进入编辑，失焦必须退出编辑");
    }

    #[test]
    fn blur_before_window_ever_activates_does_not_end_edit() {
        // 从启动器新建便签时窗口进入编辑那一刻还不是 key：激活完成前的抖动（先收到失焦）不能把刚开的编辑关掉；
        // 激活之后再失焦才退出。
        let mut guard = EditBlurGuard::default();
        guard.enter(false);
        assert!(!guard.on_activation(true, false));
        assert!(!guard.on_activation(true, true));
        assert!(guard.on_activation(true, false));

        // 退出编辑后再失焦不应重复触发退出。
        guard.reset();
        assert!(!guard.on_activation(false, false));
    }

    #[test]
    fn dock_tween_eases_out_and_lands_exactly_on_target() {
        // 悬停弹出原来是一次 setFrame 直接跳到卡片尺寸（CARM-142「不丝滑」）。过渡要先快后慢、逐帧单调长大，
        // 且最后一帧必须精确落在目标 frame：差一两个点，悬停命中和队列里相邻耳标的位置就会错开。
        let tab = Frame { x: 1490.0, y: 400.0, w: 22.0, h: 64.0 };
        let card = Frame { x: 1232.0, y: 332.0, w: 280.0, h: 200.0 };
        assert_eq!(tween_frame(tab, card, 0.0), tab);
        assert_eq!(tween_frame(tab, card, 1.0), card);
        assert_eq!(tween_frame(tab, card, 1.7), card);

        let mut prev_w = tab.w;
        for step in 1..20 {
            let f = tween_frame(tab, card, f64::from(step) / 20.0);
            assert!(f.w >= prev_w, "宽度必须单调变化：{f:?}");
            assert!(f.x + f.w <= card.x + card.w + 0.5, "右侧停靠卡片在过渡中也要贴着屏幕边：{f:?}");
            prev_w = f.w;
        }
        // ease-out：前一半时间走完大半距离，弹出时手感跟手。
        let half = tween_frame(tab, card, 0.5);
        assert!(half.w - tab.w > (card.w - tab.w) * 0.8, "{half:?}");
    }

    #[test]
    fn only_visible_docked_size_changes_and_make_way_moves_are_tweened() {
        // 耳标 ↔ 卡片（尺寸变化）总是过渡；只挪位置的，展开的卡片换了（让位 / 归位，CARM-143）才滑，
        // 新建 / 删除的队列重排要直接到位，否则新建一张便签整列耳标都会漂（CARM-142）；
        // 刚显示出来的窗口和自由浮窗也不做过渡。
        let tab = Frame { x: 1490.0, y: 400.0, w: 22.0, h: 64.0 };
        let card = Frame { x: 1232.0, y: 332.0, w: 280.0, h: 200.0 };
        let moved_tab = Frame { y: 480.0, ..tab };
        assert!(animates_dock_transition(true, true, tab, card, false));
        assert!(animates_dock_transition(true, true, card, tab, false));
        assert!(!animates_dock_transition(true, true, tab, moved_tab, false));
        assert!(animates_dock_transition(true, true, tab, moved_tab, true));
        assert!(!animates_dock_transition(true, true, tab, tab, true));
        assert!(!animates_dock_transition(true, false, tab, card, true));
        assert!(!animates_dock_transition(false, true, tab, card, true));
    }
}
