//! 剪贴板历史：后台轮询采集、SQLite 持久化、范围内浏览 / 搜索、选中写回并粘贴。
//!
//! 查询规则：
//! - 范围「剪贴板」（前缀 `cb ` / `clip ` / `剪贴板 ` / `剪切板 `，由框架解析）：
//!   查询为空时按时间列出（按天分组），否则在全部历史里做子串匹配；筛选 全部 / 文本 / 图片 / 文件。
//! - 全局搜索：查询 ≥ 3 个字符时，最多给 3 条首行高度匹配的历史，分数压在 300 以下，
//!   不淹没应用结果。
//! - 首页「快捷命令」里放「剪贴板历史」入口。
//! - 置顶（⌘K「置顶」）：空查询浏览时排在最前（分组「置顶」），按保留天数清理时跳过。
//! - 按复制顺序合并粘贴：从选中的这条到最新的文本条目，按复制先后用换行连成一段粘贴。
//!
//! 采集遵守 `config.clipboard`：enabled、retention_days、record_images、skip_concealed、
//! ignore_apps、auto_paste（环境变量 `HELMP_CLIPBOARD_AUTOPASTE` 可覆盖）。
//!
//! `query*()` 不碰 SQLite。匹配用内存索引，图片文件的存在性在后台查询时检查。

pub mod macos;
mod present;
mod store;
mod watcher;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};

use super::files::is_preview_image;
use crate::config::ClipboardConfig;
use crate::engine::{MAX_RESULTS, commands_section};
use crate::i18n::{Lang, tr, trf};
use crate::provider::{
    Action, Block, Detail, Icon, Item, NamedAction, Outcome, Provider, Scope, Tint,
};
use present::{Clock, TextKind};
use store::{Added, Entry, Format, Kind, MAX_BYTES, NewClip, RICH_TYPES, Source, Store};
use watcher::Read;

const PROVIDER_ID: &str = "clipboard";
const PREFIXES: [&str; 4] = ["cb ", "clip ", "剪贴板 ", "剪切板 "];
/// 分段筛选：(中文, 英文, 类型)。筛选名既是显示文字也是传回 `query_scoped` 的键，
/// 进入范围后可能切换语言，所以比较时中英两种名字都认。
const FILTERS: [(&str, &str, Option<Kind>); 4] = [
    ("全部", "All", None),
    ("文本", "Text", Some(Kind::Text)),
    ("图片", "Images", Some(Kind::Image)),
    ("文件", "Files", Some(Kind::Files)),
];
/// 内存索引里每条可搜索的字符数上限（避免巨型文本拖慢每次按键）。
const PREVIEW_CHARS: usize = 4096;
const TITLE_CHARS: usize = 80;
/// 范围内的分数基线：引擎按分数排序（同分按标题），用「基线 − 名次」把我们自己的顺序编码进分数。
const BROWSE_BASE: u32 = 100_000;
/// 无前缀时的分数上限（不含），低于应用的子序列匹配分 400。
const AMBIENT_CEILING: u32 = 300;
const AMBIENT_LIMIT: usize = 3;
const AMBIENT_MIN_CHARS: usize = 3;
/// 首行档位，与 `matcher::score` 的完全相等 / 前缀 / 子串三档对齐。
const EXACT_TIER: u32 = 1000;
const PREFIX_TIER: u32 = 900;
const SUBSTRING_TIER: u32 = 700;
/// 正文命中但首行不命中时的档位（介于子串 700 与子序列 400 之间）。
const BODY_TIER: u32 = 600;
/// 首页「快捷命令」里的分数：排在「截图识别文字」（720）与翻译之后。
const SUGGESTION_SCORE: u32 = 700;
/// 覆盖 `clipboard.auto_paste`：`0` 只复制不粘贴（端到端测试用，免得往前台 App 里乱贴），`1` 强制粘贴。
const AUTOPASTE_ENV: &str = "HELMP_CLIPBOARD_AUTOPASTE";
/// 覆盖辅助功能权限的判断：`0` 未授权、`1` 已授权。端到端测试用，结果不随跑测试的终端有没有授权而变。
const ACCESSIBILITY_ENV: &str = "HELMP_ACCESSIBILITY_TRUSTED";
/// 过期清理的间隔；保留天数改了会立即清理一次。
const PRUNE_INTERVAL: Duration = Duration::from_secs(3600);
const DAY_MS: i64 = 86_400_000;

/// 已启动的实例，供设置窗口「清空全部历史」使用（它拿不到 provider 对象）。
static SHARED: OnceLock<Arc<Inner>> = OnceLock::new();

/// 在这个时刻之前不记录剪贴板变化（见 `pause_recording`）。
static PAUSED_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

/// 暂停记录剪贴板变化，直到返回的守卫被丢弃后再过两个轮询周期。
/// 翻译取词会模拟 ⌘C 再还原用户剪贴板：中间态是别人的选中文字，还原也不是用户的新复制，都不该进历史。
pub fn pause_recording(at_most: Duration) -> PauseGuard {
    set_paused_until(Instant::now() + at_most);
    PauseGuard
}

pub struct PauseGuard;

impl Drop for PauseGuard {
    fn drop(&mut self) {
        // 多留两个周期：保证轮询线程在暂停期内至少看到一次还原后的 changeCount，并把它当作已处理。
        set_paused_until(Instant::now() + watcher::POLL_INTERVAL * 2);
    }
}

fn set_paused_until(at: Instant) {
    *PAUSED_UNTIL.lock().expect("clipboard pause poisoned") = Some(at);
}

/// 是否采集系统剪贴板。命令行（`helmp query` / `run`）是一次性进程，只读历史，
/// 不能顺手把用户当前的剪贴板写进历史——脚本里调 CLI 时用户根本不知道。
static CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 在 `start` 之前调用：之后启动的剪贴板插件只打开历史库，不采集也不监听。
pub fn disable_capture() {
    CAPTURE.store(false, std::sync::atomic::Ordering::SeqCst);
}

fn capture_enabled() -> bool {
    CAPTURE.load(std::sync::atomic::Ordering::SeqCst)
}

fn recording_paused() -> bool {
    PAUSED_UNTIL
        .lock()
        .expect("clipboard pause poisoned")
        .is_some_and(|until| Instant::now() < until)
}

pub struct Clipboard {
    inner: Arc<Inner>,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner::default()),
        }
    }

    fn item(&self, indexed: &Indexed, score: u32, badge: String, view: &View) -> Item {
        let id = indexed.id;
        let pick = |mode: PasteMode| {
            let inner = Arc::clone(&self.inner);
            Action::new(move || inner.paste(id, mode))
        };
        let mut actions = vec![NamedAction::new(
            tr("复制", "Copy"),
            Some("⌘C"),
            pick(PasteMode::Copy),
        )];
        if indexed.kind != Kind::Image {
            actions.push(NamedAction::new(
                tr("粘贴为纯文本", "Paste as Plain Text"),
                Some("⌥↵"),
                pick(PasteMode::PlainText),
            ));
        }
        if indexed.text_kind == TextKind::Link
            && let Some(url) = present::link_url(&indexed.preview)
        {
            actions.push(NamedAction::new(
                tr("在浏览器中打开", "Open in Browser"),
                Some("⌘O"),
                Action::open(url),
            ));
        }
        if indexed.kind == Kind::Files
            && let Some(first) = indexed.preview.lines().next()
        {
            let path = first.to_string();
            actions.push(NamedAction::new(
                tr("在访达中显示", "Show in Finder"),
                Some("⌘↵"),
                Action::new(move || reveal_in_finder(&path)),
            ));
        }
        let pin = !indexed.pinned;
        let inner = Arc::clone(&self.inner);
        actions.push(NamedAction::new(
            if pin {
                tr("置顶", "Pin")
            } else {
                tr("取消置顶", "Unpin")
            },
            Some("⌘P"),
            Action::new(move || {
                inner.set_pinned(id, pin)?;
                Ok(Outcome::Done)
            })
            .keep_open(),
        ));
        if indexed.kind != Kind::Image {
            let inner = Arc::clone(&self.inner);
            actions.push(NamedAction::new(
                tr(
                    "按复制顺序合并粘贴到最新",
                    "Paste Through Latest in Copy Order",
                ),
                None,
                Action::new(move || inner.paste_sequence(id)),
            ));
        }
        let inner = Arc::clone(&self.inner);
        actions.push(NamedAction::new(
            tr("删除", "Delete"),
            Some("⌘⌫"),
            // 删除后面板不隐藏、原地刷新列表。
            Action::new(move || {
                inner.delete(id)?;
                Ok(Outcome::Done)
            })
            .keep_open(),
        ));
        Item {
            id: format!("{PROVIDER_ID}:{id}"),
            title: indexed.title_in(crate::i18n::lang()),
            subtitle: present::subtitle(indexed, view.clock),
            badge,
            score,
            action: pick(PasteMode::Paste),
            double_click_copy: Some(pick(PasteMode::Recopy)),
            action_title: view.action_title.clone(),
            icon: present::icon(indexed),
            actions,
            detail: Some(present::detail(indexed, view.clock)),
            ..Item::blank()
        }
    }
}

/// 采集时生效的剪贴板设置。在设置 › 扩展里关掉「剪贴板历史」也等于关闭记录：
/// 用户关掉这个扩展后，剪贴板内容不能还在悄悄写进历史库。
fn recording(config: &crate::config::Config) -> ClipboardConfig {
    let mut clipboard = config.clipboard.clone();
    clipboard.enabled &= config
        .extensions
        .get(PROVIDER_ID)
        .is_none_or(|ext| ext.enabled);
    clipboard
}

impl Provider for Clipboard {
    fn id(&self) -> &'static str {
        PROVIDER_ID
    }

    fn start(&self) -> Result<()> {
        let dir = crate::paths::data_dir()?;
        // 打开时会补建新列 / 新表（迁移）：失败就是用户的历史打不开，必须报上来。错误里只有路径和 SQLite 信息。
        if let Err(err) = Store::open(&dir).and_then(|store| self.inner.open(store)) {
            crate::telemetry::report("clipboard.open", &err);
            return Err(err);
        }
        if SHARED.set(Arc::clone(&self.inner)).is_err() {
            eprintln!("helmp: 剪贴板 provider 被启动了两次，清空历史只作用于第一个实例");
        }

        let config = crate::config::get();
        let mut retention = config.clipboard.retention_days();
        self.inner.prune(&config.clipboard)?;
        let mut pruned_at = Instant::now();
        if !capture_enabled() {
            return Ok(());
        }

        // 预热 NSWorkspace / 辅助功能查询：首次调用有上百毫秒的一次性初始化，别让第一次按键来付。
        let _ = View::now();

        let pasteboard = macos::SystemPasteboard;
        let mut last = None;
        // 启动时采集一次当前剪贴板。来源未知（此时前台是终端或启动器自己），记为空。
        self.inner.handle(
            watcher::poll(&pasteboard, &mut last, &recording(&config), None),
            None,
        )?;

        let inner = Arc::clone(&self.inner);
        std::thread::Builder::new()
            .name("helmp-clipboard-watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(watcher::POLL_INTERVAL);
                    let full = crate::config::get();
                    let config = &full.clipboard;
                    if retention != config.retention_days() || pruned_at.elapsed() >= PRUNE_INTERVAL
                    {
                        if let Err(err) = inner.prune(config) {
                            eprintln!("helmp: 清理过期剪贴板历史失败：{err:#}");
                            crate::telemetry::report("clipboard.prune", &err);
                        }
                        retention = config.retention_days();
                        pruned_at = Instant::now();
                    }
                    let count = watcher::Pasteboard::change_count(&pasteboard);
                    if last == Some(count) {
                        continue;
                    }
                    if recording_paused() {
                        // 暂停期间的变化当作已处理：恢复记录后不会把还原的内容再记一遍。
                        last = Some(count);
                        continue;
                    }
                    let source = macos::frontmost_app();
                    let read =
                        watcher::poll(&pasteboard, &mut last, &recording(&full), source.as_ref());
                    if let Err(err) = inner.handle(read, source) {
                        eprintln!("helmp: 剪贴板采集失败：{err:#}");
                        crate::telemetry::report("clipboard.capture", &err);
                    }
                }
            })
            .context(tr(
                "启动剪贴板轮询线程",
                "Couldn’t start the clipboard polling thread",
            ))?;
        Ok(())
    }

    fn query(&self, query: &str) -> Vec<Item> {
        // 首页「快捷命令」里有「剪贴板历史」，全局搜它的名字也得能找到入口（与「翻译」一致）。
        let mut items: Vec<Item> = ENTRY_KEYWORDS
            .iter()
            .filter(|_| !query.trim().is_empty())
            .filter_map(|keyword| crate::matcher::score(query, keyword))
            .max()
            .map(|score| entry(badge(), score))
            .into_iter()
            .collect();
        let hits: Vec<_> = {
            let index = self.inner.index.read().expect("clipboard index poisoned");
            ambient(&index, query)
                .into_iter()
                .map(|(position, score)| (index[position].clone(), score))
                .collect()
        };
        if hits.is_empty() {
            return items;
        }
        let view = View::now();
        items.extend(
            hits.iter()
                .map(|(indexed, score)| self.item(indexed, *score, badge().into(), &view)),
        );
        items
    }

    fn scope(&self) -> Option<Scope> {
        let count = self
            .inner
            .index
            .read()
            .expect("clipboard index poisoned")
            .len();
        Some(Scope {
            id: PROVIDER_ID.into(),
            label: tr("剪贴板", "Clipboard").into(),
            tint: Tint::Orange,
            prefixes: PREFIXES.iter().map(|prefix| prefix.to_string()).collect(),
            placeholder: if count == 1 {
                tr("搜索 1 条记录", "Search 1 item").into()
            } else {
                trf!(
                    "搜索 {} 条记录",
                    "Search {} items",
                    present::thousands(count)
                )
            },
            filters: FILTERS
                .iter()
                .map(|(zh, en, _)| tr(zh, en).to_string())
                .collect(),
        })
    }

    fn query_scoped(&self, query: &str, filter: &str) -> Vec<Item> {
        let view = View::now();
        let query = query.trim();
        let hits: Vec<_> = {
            // 图片可能在外接盘上，释放索引锁后再检查，避免卡住剪贴板采集。
            let index = self.inner.index.read().expect("clipboard index poisoned");
            browse(&index, query, kind_filter(filter))
                .into_iter()
                .map(|(position, score)| (index[position].clone(), score))
                .collect()
        };
        if hits.is_empty() && query.is_empty() && kind_filter(filter).is_none() {
            // 一条记录都没有：说清原因，回车有去处。搜不到、筛选没命中不走这里（那是「没有匹配」）。
            return vec![empty_state(recording(&crate::config::get()).enabled)];
        }
        hits.iter()
            .map(|(indexed, score)| {
                // 空查询按时间浏览，按天分组（设计稿的「今天」）；搜索时按匹配度排序，不再分天。
                let pinned_to_top = query.is_empty() && indexed.pinned;
                let badge = if pinned_to_top {
                    tr("置顶", "Pinned").into()
                } else if query.is_empty() {
                    present::day_label(view.clock, indexed.copied_at_ms)
                } else {
                    badge().into()
                };
                Item {
                    // 置顶组排在最前，但进入剪贴板时默认选中最近一条，而不是置顶的那条。
                    pinned_to_top,
                    ..self.item(indexed, *score, badge, &view)
                }
            })
            .collect()
    }

    fn suggestions(&self) -> Vec<Item> {
        vec![entry(commands_section(), SUGGESTION_SCORE)]
    }
}

/// 剪贴板范围里一条记录都没有时的那一行。以前整块面板只有一句「没有结果」：
/// 用户分不清是自己关了记录、还是确实没复制过，也不知道下一步去哪。
/// - 记录关着（设置里关了，或扩展被停用）：直说，回车去设置里打开；
/// - 开着但还没有记录：说明复制后会出现在这里，回车去看设置（忽略的 App、保留时长）。
fn empty_state(recording: bool) -> Item {
    let (title, subtitle) = if recording {
        (
            tr("还没有记录", "Nothing copied yet"),
            tr(
                "复制文字、图片或文件后会出现在这里",
                "Text, images and files you copy will show up here",
            ),
        )
    } else {
        (
            tr("剪贴板历史已关闭", "Clipboard history is off"),
            tr(
                "现在复制的内容不会被记录，按回车去设置里打开",
                "Nothing you copy is being saved. Press Return to turn it on in Settings",
            ),
        )
    };
    let icon = Icon::Symbol {
        name: "clipboard-list",
        tint: Tint::Orange,
    };
    Item {
        id: format!("{PROVIDER_ID}:{EMPTY_STATE}"),
        title: title.into(),
        subtitle: subtitle.into(),
        badge: badge().into(),
        icon: icon.clone(),
        action: Action::new(|| Ok(Outcome::OpenSettingsPage(crate::settings::Page::Clipboard))),
        action_title: tr("打开设置", "Open Settings").into(),
        detail: Some(Detail {
            icon,
            title: title.into(),
            blocks: vec![Block::Text(subtitle.into())],
            ..Detail::default()
        }),
        ..Item::blank()
    }
}

/// 空状态那一行的 id 后半段（不是数字，不会被当成某条记录）。
const EMPTY_STATE: &str = "empty";

/// 全局搜索能找到「剪贴板历史」入口的词。范围前缀（`cb `）由框架处理，这里是不带空格时的搜索。
const ENTRY_KEYWORDS: [&str; 4] = ["剪贴板历史", "剪切板", "clipboard history", "cb"];

/// 首页 / 全局搜索里的「剪贴板历史」入口：进入剪贴板范围。
fn entry(badge: &str, score: u32) -> Item {
    Item {
        id: format!("{PROVIDER_ID}:open"),
        title: tr("剪贴板历史", "Clipboard History").into(),
        subtitle: tr("浏览并粘贴你复制过的内容", "Browse and paste what you’ve copied").into(),
        badge: badge.into(),
        score,
        icon: Icon::Symbol {
            name: "clipboard-list",
            tint: Tint::Orange,
        },
        accessories: crate::hotkey::hint_keys(PROVIDER_ID),
        action: Action::enter_scope(PROVIDER_ID),
        action_title: tr("打开", "Open").into(),
        ..Item::blank()
    }
}

/// 清空全部剪贴板历史（含图片文件），返回删除的条数。设置窗口「清空全部历史…」调用。
/// provider 已启动时同时清掉内存索引；未启动时直接清数据库。
pub fn clear_history() -> Result<usize> {
    match SHARED.get() {
        Some(inner) => inner.clear(),
        None => Store::open(&crate::paths::data_dir()?)?.clear(),
    }
}

/// 剪贴板历史的条数与磁盘占用（字节），给设置窗口「共 3,482 条 · 占用 46 MB」。
pub fn history_stats() -> Result<(usize, u64)> {
    let dir = crate::paths::data_dir()?;
    match SHARED.get() {
        Some(inner) => {
            let guard = inner.store.lock().expect("clipboard store poisoned");
            guard.as_ref().context(not_ready())?.stats(&dir)
        }
        None => Store::open(&dir)?.stats(&dir),
    }
}

/// 一次查询共用的上下文：时间、主操作的名字（粘贴到哪个 App）。
struct View {
    clock: Clock,
    action_title: String,
}

impl View {
    fn now() -> Self {
        // 按用户的设置写主操作：要粘贴却没有辅助功能权限时，执行后会说明并给出授权入口（见 `after_copy`）。
        let action_title = if paste_wanted(&crate::config::get().clipboard) {
            // 面板收起后焦点会还给唤起前的 App，就是这里取到的前台应用。
            match macos::frontmost_app() {
                Some(app) => trf!("粘贴到{}", "Paste to {}", app.name),
                None => tr("粘贴到前台应用", "Paste to Frontmost App").into(),
            }
        } else {
            tr("复制到剪贴板", "Copy to Clipboard").into()
        };
        Self {
            clock: Clock::now(),
            action_title,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteMode {
    /// 按原格式写回并粘贴（主操作）。
    Paste,
    /// 双击触发 ⌘C，重新复制原格式，再按设置粘贴。
    Recopy,
    /// 只写回剪贴板。
    Copy,
    /// 以纯文本写回并粘贴（文件条目粘贴成路径）。
    PlainText,
}

impl PasteMode {
    fn event_name(self) -> &'static str {
        match self {
            PasteMode::Paste | PasteMode::Recopy => "paste",
            PasteMode::Copy => "copy",
            PasteMode::PlainText => "plain_text",
        }
    }
}

/// 写回的富文本种类的上报短名。只可能是 [`RICH_TYPES`] 表里的值。
fn format_names(formats: &[Format]) -> Vec<&'static str> {
    formats
        .iter()
        .filter_map(|format| {
            RICH_TYPES
                .iter()
                .find(|(uti, _)| *uti == format.uti)
                .map(|(_, name)| *name)
        })
        .collect()
}

#[derive(Default)]
struct Inner {
    /// `start` 之前为 `None`。
    store: Mutex<Option<Store>>,
    /// 新的在前。锁顺序：先 store 后 index。
    index: RwLock<Vec<Indexed>>,
}

impl Inner {
    fn open(&self, store: Store) -> Result<()> {
        let entries = store.load_all(PREVIEW_CHARS)?;
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        *self.index.write().expect("clipboard index poisoned") = entries
            .iter()
            .map(|entry| Indexed::new(entry, image_path(&store, entry)))
            .collect();
        *guard = Some(store);
        Ok(())
    }

    fn handle(&self, read: Read, source: Option<Source>) -> Result<()> {
        match read {
            Read::Clip(clip) => self.record(clip, source.as_ref()),
            Read::Oversize { kind, bytes } => {
                eprintln!("helmp: clipboard: skipped {kind} ({bytes} bytes, limit {MAX_BYTES})");
                let guard = self.store.lock().expect("clipboard store poisoned");
                guard
                    .as_ref()
                    .context(not_ready())?
                    .log_oversize(now_ms(), kind, bytes)
            }
            Read::Unchanged | Read::Private(_) | Read::Empty | Read::Ignored(_) => Ok(()),
        }
    }

    fn record(&self, clip: NewClip, source: Option<&Source>) -> Result<()> {
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        let store = guard.as_mut().context(not_ready())?;
        let now = now_ms();
        let (entry, added) = store.add(clip, source, now)?;
        self.move_to_front(&entry, image_path(store, &entry));
        if added == Added::New {
            self.trim_to_budget(store, now)?;
        }
        Ok(())
    }

    fn move_to_front(&self, entry: &Entry, image_path: Option<PathBuf>) {
        let entry = Indexed::new(entry, image_path);
        let mut index = self.index.write().expect("clipboard index poisoned");
        index.retain(|indexed| indexed.id != entry.id);
        index.insert(0, entry);
    }

    /// 按保留天数和内容预算清理历史，返回删除条数。
    fn prune(&self, config: &ClipboardConfig) -> Result<usize> {
        let now = now_ms();
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        let store = guard.as_mut().context(not_ready())?;
        let expired = match retention_cutoff(config, now) {
            Some(cutoff) => self.remove_from_index(store.prune_before(cutoff)?),
            None => 0,
        };
        let trimmed = self.trim_to_budget(store, now)?;
        if capture_enabled() {
            store.prune_skip_log(three_days_ago(now))?;
            store.reclaim_space()?;
        }
        Ok(expired + trimmed)
    }

    fn trim_to_budget(&self, store: &mut Store, now: i64) -> Result<usize> {
        Ok(self.remove_from_index(store.prune_over_budget(three_days_ago(now), MAX_BYTES)?))
    }

    fn remove_from_index(&self, removed: Vec<i64>) -> usize {
        if !removed.is_empty() {
            let removed: std::collections::HashSet<_> = removed.iter().copied().collect();
            self.index
                .write()
                .expect("clipboard index poisoned")
                .retain(|indexed| !removed.contains(&indexed.id));
        }
        removed.len()
    }

    fn set_pinned(&self, id: i64, pinned: bool) -> Result<()> {
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        let store = guard.as_mut().context(not_ready())?;
        let entry = store.set_pinned(id, pinned)?;
        let mut index = self.index.write().expect("clipboard index poisoned");
        if let Some(indexed) = index.iter_mut().find(|indexed| indexed.id == entry.id) {
            indexed.pinned = entry.pinned;
        }
        Ok(())
    }

    /// 从第 `id` 条到最新的文本 / 文件条目，按复制先后（旧的在前）用换行连成一段，写回并粘贴。
    fn paste_sequence(&self, id: i64) -> Result<Outcome> {
        let ids: Vec<i64> = {
            let index = self.index.read().expect("clipboard index poisoned");
            sequence_ids(&index, id).with_context(|| missing(id))?
        };
        let detail = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(" ");
        if let Some(outcome) = crate::effects::dry("paste-sequence", &detail) {
            return Ok(outcome);
        }
        let text = {
            let guard = self.store.lock().expect("clipboard store poisoned");
            let store = guard.as_ref().context(not_ready())?;
            let mut parts = Vec::new();
            for id in &ids {
                parts.push(store.get(*id)?.with_context(|| missing(*id))?.content);
            }
            parts.join("\n")
        };
        paste_text(&text)
    }

    fn delete(&self, id: i64) -> Result<()> {
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        let store = guard.as_mut().context(not_ready())?;
        anyhow::ensure!(store.delete(id)?, missing(id));
        self.index
            .write()
            .expect("clipboard index poisoned")
            .retain(|indexed| indexed.id != id);
        Ok(())
    }

    fn clear(&self) -> Result<usize> {
        let mut guard = self.store.lock().expect("clipboard store poisoned");
        let store = guard.as_mut().context(not_ready())?;
        let removed = store.clear()?;
        self.index
            .write()
            .expect("clipboard index poisoned")
            .clear();
        Ok(removed)
    }

    /// 选中某条：写回系统剪贴板、移到最前；需要粘贴时再模拟 ⌘V（没有辅助功能权限时说明并给出授权入口）。
    fn paste(&self, id: i64, mode: PasteMode) -> Result<Outcome> {
        let next = after_copy(
            mode != PasteMode::Copy && paste_wanted(&crate::config::get().clipboard),
            accessibility_trusted(),
        );
        // 历史里只有路径：原文件没了就停在这里，剪贴板不动、也不粘贴。照写的话，有的 App 什么都贴不出来，
        // 有的贴出一段路径文字，用户不知道为什么。
        let gone = self
            .missing_files(id, mode)
            .inspect_err(|err| crate::telemetry::report("clipboard.paste", err))?;
        if !gone.missing.is_empty() {
            crate::telemetry::clipboard_files_missing(
                mode.event_name(),
                gone.missing.len() == gone.total,
            );
            return Ok(Outcome::Show(missing_files_detail(&gone)));
        }
        if let Some(outcome) = crate::effects::dry("paste", &format!("{id} {mode:?}")) {
            // 演练不写剪贴板，但「没权限所以不会粘贴」照样要报出来。
            return Ok(match next {
                AfterCopy::NeedsAccessibility => Outcome::Show(accessibility_detail()),
                AfterCopy::Done | AfterCopy::Paste => outcome,
            });
        }
        // 读库或写剪贴板失败报 Sentry（错误里只有条目 id 和路径，没有内容）。
        // 之后「焦点没回来所以没发 ⌘V」是使用中的正常情况，不报。
        self.write_back(id, mode)
            .inspect_err(|err| crate::telemetry::report("clipboard.paste", err))?;
        {
            let mut guard = self.store.lock().expect("clipboard store poisoned");
            let store = guard.as_mut().context(not_ready())?;
            let touched = store.touch(id, now_ms())?;
            let path = self::image_path(store, &touched);
            self.move_to_front(&touched, path);
        }
        match next {
            AfterCopy::Done => Ok(Outcome::Done),
            AfterCopy::NeedsAccessibility => Ok(Outcome::Show(accessibility_detail())),
            AfterCopy::Paste => {
                // 等启动器面板隐藏、键盘焦点回到原来的 App（send_paste 还会确认前台已经换过去）。
                std::thread::sleep(Duration::from_millis(80));
                macos::send_paste()?;
                Ok(Outcome::Done)
            }
        }
    }

    /// 要把文件放回剪贴板时，先找出其中已经不在原处的。粘贴成路径文字不需要文件还在，不查。
    fn missing_files(&self, id: i64, mode: PasteMode) -> Result<MissingFiles> {
        if mode == PasteMode::PlainText {
            return Ok(MissingFiles::default());
        }
        let entry = {
            // 文件可能在很慢的网络盘上，取出条目就放锁，别卡住剪贴板采集。
            let guard = self.store.lock().expect("clipboard store poisoned");
            let store = guard.as_ref().context(not_ready())?;
            store.get(id)?.with_context(|| missing(id))?
        };
        Ok(MissingFiles {
            total: entry.file_paths().count(),
            missing: entry
                .file_paths()
                .filter(|path| is_gone(path))
                .map(Path::to_path_buf)
                .collect(),
        })
    }

    /// 按 `mode` 把第 `id` 条写回系统剪贴板：原样粘贴 / 复制时连同富文本表示一起写，纯文本粘贴只写文字。
    fn write_back(&self, id: i64, mode: PasteMode) -> Result<()> {
        let (entry, image_path, formats) = {
            let guard = self.store.lock().expect("clipboard store poisoned");
            let store = guard.as_ref().context(not_ready())?;
            let entry = store.get(id)?.with_context(|| missing(id))?;
            let image_path = store.image_path(&entry);
            let formats = match (mode, entry.kind) {
                (PasteMode::Paste | PasteMode::Recopy | PasteMode::Copy, Kind::Text) => {
                    store.formats(id)?
                }
                _ => Vec::new(),
            };
            (entry, image_path, formats)
        };
        let written = match mode {
            PasteMode::PlainText => as_plain_text(&entry)?,
            PasteMode::Paste | PasteMode::Recopy | PasteMode::Copy => entry,
        };
        // 双击是显式复制，不能让需要同步剪贴板的应用把它当成临时内容跳过。
        let marker = if mode == PasteMode::Recopy {
            watcher::REPLAYED_TYPE
        } else {
            watcher::TRANSIENT_TYPE
        };
        macos::write(&written, &image_path, &formats, marker)?;
        match written.kind {
            Kind::Text => {
                crate::telemetry::clipboard_paste(mode.event_name(), &format_names(&formats));
            }
            Kind::Files => crate::telemetry::clipboard_paste(mode.event_name(), &["files"]),
            Kind::Image => {}
        }
        Ok(())
    }
}

/// 一条文件记录里有几个文件、哪些已经不在原处。
#[derive(Default)]
struct MissingFiles {
    total: usize,
    missing: Vec<PathBuf>,
}

/// 路径上确实没有东西了。没权限看、读盘出错都不算：说不准的时候照常放回，不拦用户。
/// 不跟随符号链接：复制的就是链接本身，它指向哪里、目标在不在都不影响。
fn is_gone(path: &Path) -> bool {
    path.symlink_metadata().is_err_and(|err| {
        matches!(
            err.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
    })
}

/// 「按复制顺序合并粘贴」要粘的条目：从 `id` 这条到最新（索引新的在前），跳过图片，旧的在前。
/// 置顶条目不按时间排，不算在区间里（选中的就是置顶条目时只粘它自己）。
fn sequence_ids(index: &[Indexed], id: i64) -> Option<Vec<i64>> {
    let position = index.iter().position(|indexed| indexed.id == id)?;
    let selected = &index[position];
    if selected.pinned {
        return Some(vec![id]);
    }
    let mut ids: Vec<i64> = index[..=position]
        .iter()
        .filter(|indexed| indexed.kind != Kind::Image && !indexed.pinned)
        .map(|indexed| indexed.id)
        .collect();
    ids.reverse();
    Some(ids)
}

/// 系统剪贴板里当前的纯文本（片段的 `{clipboard}`）。只读，不记录。
pub fn current_text() -> Option<String> {
    use watcher::Pasteboard as _;
    macos::SystemPasteboard.text()
}

/// 把一段文字写进剪贴板并粘贴到前台 App（片段、合并粘贴共用）。
///
/// 写入时打 TransientType 标记、暂停记录：这段文字不进剪贴板历史。粘贴后约 300 ms 把原来的纯文本剪贴板
/// 还原回去（原来是图片 / 文件时不还原，避免丢格式——这时剪贴板里留着粘贴的文字）。
/// 没有辅助功能权限或关了自动粘贴时只复制，返回提示。
pub fn paste_text(text: &str) -> Result<Outcome> {
    paste_text_then(text, 0)
}

/// 同 [`paste_text`]，粘贴后再按 `left` 次 ←，把光标放回 `{cursor}` 的位置。
pub fn paste_text_then(text: &str, left: usize) -> Result<Outcome> {
    let detail = if left > 0 {
        format!("{text} [cursor ←{left}]")
    } else {
        text.to_string()
    };
    let next = after_copy(paste_wanted(&crate::config::get().clipboard), accessibility_trusted());
    if let Some(outcome) = crate::effects::dry("paste", &detail) {
        return Ok(match next {
            AfterCopy::NeedsAccessibility => Outcome::Show(accessibility_detail()),
            AfterCopy::Done | AfterCopy::Paste => outcome,
        });
    }
    let _pause = pause_recording(Duration::from_secs(3));
    let previous = {
        use watcher::Pasteboard as _;
        let pasteboard = macos::SystemPasteboard;
        let plain_only = pasteboard.types().iter().all(|ty| {
            ty.starts_with("public.utf8")
                || ty == "NSStringPboardType"
                || ty.starts_with("public.utf16")
        });
        if plain_only { pasteboard.text() } else { None }
    };
    macos::write_text(text)?;
    match next {
        AfterCopy::Done => {
            return Ok(Outcome::Message(
                tr(
                    "已复制到剪贴板（关闭了自动粘贴，没有自动粘贴）",
                    "Copied to the clipboard (not pasted: auto-paste is off)",
                )
                .into(),
            ));
        }
        AfterCopy::NeedsAccessibility => return Ok(Outcome::Show(accessibility_detail())),
        AfterCopy::Paste => {}
    }
    // 等启动器面板隐藏、键盘焦点回到原来的 App。
    std::thread::sleep(Duration::from_millis(80));
    macos::send_paste()?;
    if left > 0 {
        macos::send_left_arrows(left)?;
    }
    if let Some(previous) = previous {
        std::thread::sleep(Duration::from_millis(300));
        macos::write_text(&previous)?;
    }
    Ok(Outcome::Done)
}

fn image_path(store: &Store, entry: &Entry) -> Option<PathBuf> {
    (entry.kind == Kind::Image).then(|| store.image_path(entry))
}

/// 文本原样；文件变成每行一个路径；图片没有纯文本形式。
fn as_plain_text(entry: &Entry) -> Result<Entry> {
    anyhow::ensure!(
        entry.kind != Kind::Image,
        tr("图片没有纯文本形式", "Images have no plain-text form")
    );
    Ok(Entry {
        kind: Kind::Text,
        ..entry.clone()
    })
}

fn reveal_in_finder(path: &str) -> Result<Outcome> {
    let status = std::process::Command::new("open")
        .args(["-R", path])
        .status()
        .context(tr("启动 open", "Couldn’t run open"))?;
    anyhow::ensure!(
        status.success(),
        trf!(
            "在访达中显示 {path} 失败：{status}",
            "Couldn’t show {path} in Finder: {status}"
        )
    );
    Ok(Outcome::Done)
}

/// 写回剪贴板之后做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterCopy {
    /// 只要复制（「复制」操作，或关了自动粘贴）。
    Done,
    /// 替用户按 ⌘V。
    Paste,
    /// 要粘贴，但没有辅助功能权限：系统会把模拟的 ⌘V 静默丢掉。不能假装粘贴过，要说明并给出授权入口。
    NeedsAccessibility,
}

fn after_copy(wanted: bool, trusted: bool) -> AfterCopy {
    match (wanted, trusted) {
        (false, _) => AfterCopy::Done,
        (true, true) => AfterCopy::Paste,
        (true, false) => AfterCopy::NeedsAccessibility,
    }
}

/// 用户要不要自动粘贴：环境变量优先，其次配置。
fn paste_wanted(config: &ClipboardConfig) -> bool {
    autopaste_wanted(config, std::env::var(AUTOPASTE_ENV).ok().as_deref())
}

/// 辅助功能权限（模拟按键要用），见 [`ACCESSIBILITY_ENV`]。
fn accessibility_trusted() -> bool {
    match std::env::var(ACCESSIBILITY_ENV).as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => macos::accessibility_trusted(),
    }
}

/// 已复制、但因为没有辅助功能权限没能粘贴：说明原因，按钮直达那一页系统设置。
fn accessibility_detail() -> Detail {
    Detail {
        icon: Icon::Symbol {
            name: "shield-alert",
            tint: Tint::Orange,
        },
        title: tr("需要辅助功能权限", "Accessibility Permission Needed").into(),
        tag: None,
        blocks: vec![
            Block::Text(
                tr(
                    "已复制到剪贴板，但没有自动粘贴：替你按 ⌘V 要用 macOS 的辅助功能权限。现在可以手动按 ⌘V 粘贴。",
                    "Copied to the clipboard but not pasted: pressing ⌘V for you needs macOS Accessibility permission. You can press ⌘V yourself now.",
                )
                .into(),
            ),
            Block::Text(
                tr(
                    "在「系统设置 › 隐私与安全性 › 辅助功能」里打开 Helmp，之后就会自动粘贴。",
                    "Turn on Helmp in System Settings › Privacy & Security › Accessibility to paste automatically.",
                )
                .into(),
            ),
        ],
        metadata: Vec::new(),
        actions: vec![
            NamedAction::new(
                tr("打开辅助功能设置", "Open Accessibility Settings"),
                None,
                Action::open(crate::providers::window::ACCESSIBILITY_URL),
            ),
            NamedAction::new(tr("取消", "Cancel"), Some("Esc"), Action::dismiss()),
        ],
    }
}

/// 选中的文件记录里有文件已经不在原处：说明没有粘贴、剪贴板没动，列出找不到的路径。
fn missing_files_detail(gone: &MissingFiles) -> Detail {
    let paths = gone
        .missing
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    let (title, summary) = if gone.total == 1 {
        (
            tr("原文件已不在", "The Original File Is Gone").into(),
            tr(
                "没有粘贴，剪贴板也没有改动：这个文件已被移动、改名或删除。",
                "Nothing was pasted and your clipboard is unchanged: the file was moved, renamed or deleted.",
            )
            .into(),
        )
    } else {
        let (missing, total) = (gone.missing.len(), gone.total);
        (
            trf!(
                "{total} 个文件里有 {missing} 个已不在",
                "{missing} of {total} Files Are Gone"
            ),
            trf!(
                "没有粘贴，剪贴板也没有改动：{total} 个文件里有 {missing} 个已被移动、改名或删除。",
                "Nothing was pasted and your clipboard is unchanged: {missing} of {total} files were moved, renamed or deleted."
            ),
        )
    };
    Detail {
        icon: Icon::Symbol {
            name: "file",
            tint: Tint::Orange,
        },
        title,
        blocks: vec![
            Block::Text(summary),
            Block::Code(prefix_chars(&paths, present::DETAIL_CHARS).into()),
            Block::Text(
                tr(
                    "剪贴板历史只记住文件的位置，不保存文件内容。找到文件后重新复制一次即可。",
                    "Clipboard history remembers where a file is, not what’s in it. Find the file and copy it again.",
                )
                .into(),
            ),
        ],
        ..Detail::default()
    }
}

fn autopaste_wanted(config: &ClipboardConfig, env: Option<&str>) -> bool {
    match env {
        Some("0") => false,
        Some("1") => true,
        _ => config.auto_paste,
    }
}

/// 早于这个时间（Unix 毫秒）的条目已过保留期；`None` 表示不按时间清理。
fn retention_cutoff(config: &ClipboardConfig, now_ms: i64) -> Option<i64> {
    let days = i64::from(config.retention_days()?);
    Some(now_ms - days * DAY_MS)
}

fn three_days_ago(now_ms: i64) -> i64 {
    now_ms - i64::from(ClipboardConfig::MIN_RETENTION_DAYS) * DAY_MS
}

/// 筛选名 → 类型，中英两种名字都认；未知（如 `find` 重放时传空串）按「全部」。
fn kind_filter(filter: &str) -> Option<Kind> {
    FILTERS
        .iter()
        .find(|(zh, en, _)| filter == *zh || filter == *en)
        .and_then(|(_, _, kind)| *kind)
}

/// 分组名（也是分组键）：在查询里取，查询已按语言固定。
fn badge() -> &'static str {
    tr("剪贴板", "Clipboard")
}

fn not_ready() -> &'static str {
    tr("剪贴板存储未初始化", "Clipboard storage isn’t ready yet")
}

fn missing(id: i64) -> String {
    trf!(
        "剪贴板历史里没有第 {id} 条",
        "Clipboard history has no item #{id}"
    )
}

/// 内存索引中的一条。
#[derive(Debug, Clone)]
struct Indexed {
    id: i64,
    kind: Kind,
    /// 文本条目的细分（非文本为 `Plain`）。
    text_kind: TextKind,
    /// 标题里不随语言变的部分：文本首行、第一个文件名；图片和空白文本为空。显示用 `title_in`。
    title: String,
    /// 首行档位用的小写标题，固定按中文标题算（与界面语言无关，搜索结果不随切换语言变）。
    title_lower: String,
    /// 小写化的可搜索文本（截断到 `PREVIEW_CHARS`）。
    haystack: String,
    /// 详情区展示的原文（截断到 `present::DETAIL_CHARS`）；文件是每行一个路径。
    preview: String,
    /// 文本字数 / 文件个数。
    count: usize,
    image_path: Option<PathBuf>,
    /// 复制顺序中的图片候选。详情文本会截断，不能从它还原路径。
    file_images: Arc<[PathBuf]>,
    image_format: &'static str,
    width: u32,
    height: u32,
    source: Option<String>,
    copied_at_ms: i64,
    pinned: bool,
}

impl Indexed {
    fn new(entry: &Entry, image_path: Option<PathBuf>) -> Self {
        let searchable = prefix_chars(&entry.content, PREVIEW_CHARS);
        let title = title_of(entry.kind, searchable);
        let (haystack, count) = match entry.kind {
            Kind::Text => (searchable.to_lowercase(), entry.chars),
            Kind::Files => (searchable.to_lowercase(), entry.content.lines().count()),
            Kind::Image => (String::new(), 0),
        };
        let preview = match entry.kind {
            Kind::Text | Kind::Files => prefix_chars(&entry.content, present::DETAIL_CHARS).into(),
            Kind::Image => String::new(),
        };
        let file_images = match entry.kind {
            Kind::Files => entry
                .content
                .split_terminator('\n')
                .map(Path::new)
                .filter(|path| is_preview_image(path))
                .map(Path::to_path_buf)
                .collect(),
            Kind::Text | Kind::Image => Arc::default(),
        };
        let text_kind = match entry.kind {
            Kind::Text => present::classify(searchable),
            Kind::Files | Kind::Image => TextKind::Plain,
        };
        let mut indexed = Self {
            id: entry.id,
            kind: entry.kind,
            text_kind,
            title_lower: String::new(),
            title,
            haystack,
            preview,
            count,
            image_format: match entry.kind {
                Kind::Image => present::image_format(std::path::Path::new(&entry.content)),
                Kind::Text | Kind::Files => "",
            },
            image_path,
            file_images,
            width: entry.width,
            height: entry.height,
            source: entry.source.as_ref().map(|source| source.name.clone()),
            copied_at_ms: entry.copied_at_ms,
            pinned: entry.pinned,
        };
        indexed.title_lower = indexed.title_in(Lang::Zh).to_lowercase();
        if entry.kind == Kind::Image {
            // 图片没有正文，只能按标题搜：中英两种叫法（「图片」/ image）都要搜得到。
            indexed.haystack = format!(
                "{}\n{}",
                indexed.title_lower,
                indexed.title_in(Lang::En).to_lowercase()
            );
        }
        indexed
    }

    /// 列表标题：按语言补上「（空白）」「等 N 个文件」「图片 W × H」。
    /// 渲染时现取，不缓存，切换语言后立即生效。
    fn title_in(&self, lang: Lang) -> String {
        let zh = lang == Lang::Zh;
        match self.kind {
            Kind::Text if self.title.is_empty() => if zh { "（空白）" } else { "(Blank)" }.into(),
            Kind::Text => self.title.clone(),
            Kind::Files if self.count > 1 => {
                if zh {
                    format!("{} 等 {} 个文件", self.title, self.count)
                } else {
                    format!("{} and {} more", self.title, self.count - 1)
                }
            }
            Kind::Files => self.title.clone(),
            Kind::Image if self.width > 0 && self.height > 0 => {
                let label = if zh { "图片" } else { "Image" };
                format!("{label} {} × {}", self.width, self.height)
            }
            Kind::Image => if zh { "图片" } else { "Image" }.into(),
        }
    }
}

fn prefix_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => &text[..cut],
        None => text,
    }
}

/// 标题里不随语言变的部分（见 `Indexed::title`）。
fn title_of(kind: Kind, content: &str) -> String {
    match kind {
        Kind::Text => content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| ellipsize(line, TITLE_CHARS))
            .unwrap_or_default(),
        Kind::Files => {
            let first = content.lines().next().unwrap_or_default();
            std::path::Path::new(first)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| first.to_string())
        }
        Kind::Image => String::new(),
    }
}

fn ellipsize(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

/// 范围内：空查询按时间列出，否则全部历史子串匹配。返回 (索引下标, 分数)，已按想要的顺序编码进分数。
fn browse(index: &[Indexed], text: &str, kind: Option<Kind>) -> Vec<(usize, u32)> {
    let wanted = |indexed: &Indexed| kind.is_none_or(|kind| indexed.kind == kind);
    let positions: Vec<usize> = if text.is_empty() {
        // 置顶的排最前（各自保持新的在前），其余按时间。
        let (pinned, rest): (Vec<usize>, Vec<usize>) = (0..index.len())
            .filter(|&position| wanted(&index[position]))
            .partition(|&position| index[position].pinned);
        pinned.into_iter().chain(rest).take(MAX_RESULTS).collect()
    } else {
        let mut hits: Vec<(usize, u32)> = matches(index, text, BODY_TIER)
            .into_iter()
            .filter(|&(position, _)| wanted(&index[position]))
            .collect();
        // 稳定排序：同档位保持新的在前。
        hits.sort_by_key(|&(_, tier)| std::cmp::Reverse(tier));
        hits.truncate(MAX_RESULTS);
        hits.into_iter().map(|(position, _)| position).collect()
    };
    positions
        .into_iter()
        .enumerate()
        .map(|(rank, position)| (position, browse_score(rank)))
        .collect()
}

/// 全局搜索里顺带给的几条：只要首行就命中（子串及以上）的，正文命中不算「高度匹配」。
fn ambient(index: &[Indexed], query: &str) -> Vec<(usize, u32)> {
    let text = query.trim();
    if text.chars().count() < AMBIENT_MIN_CHARS {
        return Vec::new();
    }
    let mut hits: Vec<(usize, u32)> = matches(index, text, 0)
        .into_iter()
        .filter(|&(_, tier)| tier >= SUBSTRING_TIER)
        .collect();
    hits.sort_by_key(|&(_, tier)| std::cmp::Reverse(tier));
    hits.truncate(AMBIENT_LIMIT);
    hits.into_iter()
        .enumerate()
        .map(|(rank, (position, tier))| {
            // 700..=1000 映射到 250..=280，再按名次递减，保证 < 300。
            let score = 250 + (tier - SUBSTRING_TIER) / 10 - rank as u32;
            debug_assert!(score < AMBIENT_CEILING);
            (position, score)
        })
        .collect()
}

/// 子串预筛（小写预览里包含查询），再给首行打档位；首行不含查询时用 `body_tier`。
///
/// 没有直接调 `matcher::score`：它每次都把候选串小写化并分配内存，十万条全命中时要 ~40 ms；
/// 这里用预先小写好的首行做同样的三档判断（略去首字母档，对剪贴板内容意义不大），降到个位数毫秒。
fn matches(index: &[Indexed], text: &str, body_tier: u32) -> Vec<(usize, u32)> {
    let needle = text.to_lowercase();
    index
        .iter()
        .enumerate()
        .filter(|(_, indexed)| indexed.haystack.contains(&needle))
        .map(|(position, indexed)| {
            let title = indexed.title_lower.as_str();
            let tier = if title == needle {
                EXACT_TIER
            } else if title.starts_with(&needle) {
                PREFIX_TIER
            } else if title.contains(&needle) {
                SUBSTRING_TIER
            } else {
                body_tier
            };
            (position, tier)
        })
        .collect()
}

fn browse_score(rank: usize) -> u32 {
    BROWSE_BASE.saturating_sub(u32::try_from(rank).unwrap_or(BROWSE_BASE))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::store::ImageFormat;
    use super::store::tests::TempDir;
    use super::watcher::tests::FakePasteboard;
    use super::*;
    use crate::provider::{Block, Detail};

    fn provider_with(dir: &TempDir, clips: &[&str]) -> Clipboard {
        let provider = Clipboard::new();
        provider.inner.open(Store::open(&dir.0).unwrap()).unwrap();
        for clip in clips {
            provider
                .inner
                .record(NewClip::Text(clip.to_string()), None)
                .unwrap();
        }
        provider
    }

    fn titles(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.title.as_str()).collect()
    }

    #[test]
    fn turning_off_the_extension_stops_recording() {
        // 用户在设置 › 扩展里关掉「剪贴板历史」，期待的是不再记录，而不只是搜不到：
        // 之前轮询线程只看剪贴板页的开关，扩展关了照样把复制的内容写进历史库。
        let mut config = crate::config::Config::default();
        assert!(recording(&config).enabled);
        config.extensions.insert(
            PROVIDER_ID.into(),
            crate::config::ExtensionConfig {
                enabled: false,
                ..Default::default()
            },
        );
        let pb = FakePasteboard::default();
        pb.set_text("copied while the extension is off", &[]);
        let mut last = None;
        assert!(matches!(
            watcher::poll(&pb, &mut last, &recording(&config), None),
            Read::Ignored(_)
        ));
        assert_eq!(pb.content_reads.get(), 0, "关掉后连内容都不该读");
    }

    fn png(provider: &Clipboard, bytes: &[u8], width: u32, height: u32, source: Option<Source>) {
        let pb = FakePasteboard::default();
        pb.change.set(7);
        *pb.types.borrow_mut() = vec!["public.png".into()];
        *pb.image.borrow_mut() = Some(watcher::Image {
            bytes: bytes.to_vec(),
            format: ImageFormat::Png,
            width,
            height,
        });
        let mut last = None;
        let read = watcher::poll(&pb, &mut last, &ClipboardConfig::default(), None);
        provider.inner.handle(read, source).unwrap();
    }

    fn files(provider: &Clipboard, paths: &[&str]) {
        provider
            .inner
            .record(
                NewClip::Files(paths.iter().map(PathBuf::from).collect()),
                None,
            )
            .unwrap();
    }

    #[test]
    fn scope_declares_prefixes_filters_and_live_count() {
        // 前缀解析交给框架：前缀必须带结尾空格，否则输入 `cbr`、`clipboard` 会被误判成进入剪贴板。
        let dir = TempDir::new("scope");
        let provider = provider_with(&dir, &["a", "b", "c"]);
        let scope = provider.scope().unwrap();
        assert_eq!(scope.id, "clipboard");
        assert_eq!(scope.tint, Tint::Orange);
        assert!(scope.prefixes.iter().all(|prefix| prefix.ends_with(' ')));
        assert!(scope.prefixes.contains(&"剪切板 ".to_string()));
        assert_eq!(scope.placeholder, "搜索 3 条记录");
        assert_eq!(scope.filters, ["全部", "文本", "图片", "文件"]);
    }

    #[test]
    fn empty_scoped_query_lists_history_newest_first_grouped_by_day() {
        // 进入范围不输入就是「看看刚才复制了什么」，最新的必须在最上面，并归在「今天」下。
        let dir = TempDir::new("recent");
        let clips: Vec<String> = (0..60).map(|i| format!("clip {i}")).collect();
        let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
        let provider = provider_with(&dir, &refs);
        let mut items = provider.query_scoped("", "全部");
        assert_eq!(items.len(), 60);
        // 模拟引擎的排序（分数降序、同分按标题），顺序必须不被打乱。
        items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        assert_eq!(items[0].title, "clip 59");
        assert_eq!(items[59].title, "clip 0");
        assert!(items.iter().all(|item| item.badge == "今天"));
        assert!(items.iter().all(|item| item.id.starts_with("clipboard:")));
    }

    #[test]
    fn scoped_filters_narrow_by_kind() {
        // 分段筛选 文本 / 图片 / 文件：选「图片」时不能混进文字，否则筛选形同虚设。
        let dir = TempDir::new("filter");
        let provider = provider_with(&dir, &["hello text"]);
        png(&provider, b"\x89PNG a", 640, 220, None);
        files(&provider, &["/tmp/Q4 预算.xlsx"]);
        assert_eq!(provider.query_scoped("", "全部").len(), 3);
        assert_eq!(titles(&provider.query_scoped("", "文本")), ["hello text"]);
        assert_eq!(
            titles(&provider.query_scoped("", "图片")),
            ["图片 640 × 220"]
        );
        assert_eq!(titles(&provider.query_scoped("", "文件")), ["Q4 预算.xlsx"]);
        // 搜索与筛选叠加。
        assert!(provider.query_scoped("hello", "文件").is_empty());
        // 未知筛选（如 `find` 重放时传空串）按「全部」处理。
        assert_eq!(provider.query_scoped("", "").len(), 3);
    }

    #[test]
    fn scoped_search_covers_whole_history_with_title_hits_first() {
        let dir = TempDir::new("browse");
        let provider = provider_with(
            &dir,
            &[
                "deploy script\nsecond line",
                "foo",
                "第一行\n正文里有 deploy",
            ],
        );
        let items = provider.query_scoped(" deploy ", "全部");
        // 首行命中排在正文命中之前；正文第二行的命中也要找得到。
        assert_eq!(titles(&items), vec!["deploy script", "第一行"]);
        assert!(items.iter().all(|item| item.badge == badge()));
    }

    #[test]
    fn ambient_needs_three_chars_and_stays_below_apps() {
        // 不带前缀时剪贴板只是「顺带」，不能把应用结果挤下去。
        let dir = TempDir::new("ambient");
        let provider = provider_with(
            &dir,
            &[
                "safari tips 1",
                "safari tips 2",
                "safari tips 3",
                "safari tips 4",
                "body\nsafari",
            ],
        );
        assert!(provider.query("sa").is_empty());
        let items = provider.query("safari");
        assert_eq!(items.len(), AMBIENT_LIMIT);
        assert!(items.iter().all(|item| item.score < AMBIENT_CEILING));
        assert!(items.iter().all(|item| item.badge == badge()));
        // 正文才命中的不算高度匹配。
        assert!(!titles(&items).contains(&"body"));
        // 新的在前。
        assert_eq!(items[0].title, "safari tips 4");
        assert!(items[0].score > items[1].score && items[1].score > items[2].score);
        // 前缀由框架剥掉，全局搜索里不再自己认 `cb `：最多只有「剪贴板历史」入口，没有记录。
        let ids: Vec<_> = provider
            .query("cb ")
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(ids, ["clipboard:open"]);
    }

    #[test]
    fn global_search_finds_the_clipboard_history_entry() {
        // 首页「快捷命令」里写着「剪贴板历史」，用户照着名字搜却找不到入口，只能靠记住 `cb `。
        let dir = TempDir::new("entry");
        let provider = provider_with(&dir, &[]);
        let entry = |query: &str| {
            provider
                .query(query)
                .into_iter()
                .find(|item| item.id == "clipboard:open")
        };
        for query in [
            "剪贴板",
            "剪切板",
            "jtb",
            "clipboard",
            "Clipboard History",
            "cb",
        ] {
            let item = entry(query).unwrap_or_else(|| panic!("{query} 应找到剪贴板历史入口"));
            assert_eq!(item.badge, badge(), "{query}");
        }
        assert!(entry("safari").is_none());
        assert!(entry("  ").is_none());
    }

    #[test]
    fn concealed_clip_never_reaches_disk_or_results() {
        // 端到端地走一遍采集管线：密码管理器的内容既不能入库也不能被搜到。
        let dir = TempDir::new("concealed");
        let provider = provider_with(&dir, &[]);
        let pb = FakePasteboard::default();
        pb.set_text("hunter2-secret", &["org.nspasteboard.ConcealedType"]);
        let mut last = None;
        let read = watcher::poll(&pb, &mut last, &ClipboardConfig::default(), None);
        provider.inner.handle(read, None).unwrap();
        // 列表里只有「还没有记录」那一行，没有任何一条记录。
        assert_eq!(ids(&provider.query_scoped("", "全部")), ["clipboard:empty"]);
        let store = Store::open(&dir.0).unwrap();
        assert!(store.load_all(100).unwrap().is_empty());
    }

    #[test]
    fn duplicate_copy_moves_to_front_in_index() {
        let dir = TempDir::new("dupindex");
        let provider = provider_with(&dir, &["a", "b", "a"]);
        let items = provider.query_scoped("", "全部");
        assert_eq!(titles(&items), vec!["a", "b"]);
    }

    #[test]
    fn text_item_has_icon_subtitle_detail_and_actions() {
        // 设计稿：文本图标 + 「来源 · 时间」副标题，详情是全文 + 来源 / 复制于 / 内容，
        // ⌘K 里有复制、纯文本粘贴、删除。
        let dir = TempDir::new("textitem");
        let provider = provider_with(&dir, &[]);
        let wechat = Source {
            name: "微信".into(),
            bundle_id: Some("com.tencent.xinWeChat".into()),
        };
        provider
            .inner
            .record(NewClip::Text("会议改到周四下午三点".into()), Some(&wechat))
            .unwrap();
        let item = provider.query_scoped("", "全部").remove(0);
        assert_eq!(item.subtitle, "微信 · 刚刚");
        assert_eq!(
            item.icon,
            Icon::Symbol {
                name: "text-align-start",
                tint: Tint::Gray
            }
        );
        assert!(
            item.action_title.starts_with("粘贴到") || item.action_title == "复制到剪贴板",
            "{}",
            item.action_title
        );
        let detail = item.detail.expect("详情");
        assert_eq!(
            detail.blocks,
            vec![Block::Text("会议改到周四下午三点".into())]
        );
        let meta: Vec<(&str, &str)> = detail
            .metadata
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(meta[0], ("来源", "微信"));
        assert_eq!(meta[1].0, "复制于");
        assert!(meta[1].1.starts_with("今天 "), "{}", meta[1].1);
        assert_eq!(meta[2], ("内容", "纯文本 · 10 字"));
        let actions: Vec<(&str, Option<&str>)> = item
            .actions
            .iter()
            .map(|a| (a.title.as_str(), a.shortcut.as_deref()))
            .collect();
        assert_eq!(
            actions,
            [
                ("复制", Some("⌘C")),
                ("粘贴为纯文本", Some("⌥↵")),
                ("置顶", Some("⌘P")),
                ("按复制顺序合并粘贴到最新", None),
                ("删除", Some("⌘⌫"))
            ]
        );
    }

    #[test]
    fn long_text_detail_is_truncated_with_total_count() {
        // 几十万字的日志也可能被复制；详情区全量渲染会卡住面板，截断并说明总字数。
        let dir = TempDir::new("long");
        let long = "字".repeat(5000);
        let provider = provider_with(&dir, &[long.as_str()]);
        let detail = provider.query_scoped("", "全部").remove(0).detail.unwrap();
        let Some(Block::Text(body)) = detail.blocks.first() else {
            panic!("{detail:?}");
        };
        assert_eq!(body.chars().count(), present::DETAIL_CHARS);
        assert_eq!(
            detail.blocks.get(1),
            Some(&Block::Text(format!(
                "……共 5,000 字，这里只显示前 {} 字",
                present::DETAIL_CHARS
            )))
        );
    }

    #[test]
    fn image_item_shows_thumbnail_and_image_detail() {
        // 图片不进数据库正文而是落盘：库保持小，写回时按原格式读文件；列表用缩略图，详情显示原图。
        let dir = TempDir::new("image");
        let provider = provider_with(&dir, &[]);
        let source = Source {
            name: "截图".into(),
            bundle_id: Some("com.apple.screenshot.launcher".into()),
        };
        png(&provider, b"\x89PNG fake", 640, 220, Some(source));

        let item = provider.query_scoped("", "全部").remove(0);
        assert_eq!(item.title, "图片 640 × 220");
        assert_eq!(item.subtitle, "截图 · 刚刚");
        let Icon::Image(thumb) = &item.icon else {
            panic!("图片条目应显示缩略图：{:?}", item.icon);
        };
        assert_eq!(std::fs::read(thumb).unwrap(), b"\x89PNG fake");
        let detail: Detail = item.detail.unwrap();
        assert_eq!(detail.blocks, vec![Block::Image(thumb.clone())]);
        assert_eq!(
            detail.metadata[2],
            ("内容".to_string(), "PNG 图片 · 640 × 220".to_string())
        );
        // 图片没有纯文本形式，不提供「粘贴为纯文本」。
        assert!(item.actions.iter().all(|a| a.title != "粘贴为纯文本"));
    }

    fn file_detail(provider: &Clipboard) -> Vec<Block> {
        provider
            .query_scoped("", "Files")
            .remove(0)
            .detail
            .unwrap()
            .blocks
    }

    #[test]
    fn copied_image_file_shows_preview_and_path() {
        let dir = TempDir::new("clipboard-png");
        let provider = provider_with(&dir, &[]);
        let path = dir.0.join("copied.PNG");
        std::fs::File::create(&path).unwrap();
        let path_text = path.to_str().unwrap();
        files(&provider, &[path_text]);

        assert_eq!(
            file_detail(&provider),
            [Block::Image(path.clone()), Block::Code(path_text.into())]
        );
    }

    #[test]
    fn copied_non_image_file_shows_path_only() {
        let dir = TempDir::new("clipboard-doc");
        let provider = provider_with(&dir, &[]);
        let path = dir.0.join("copied.txt");
        std::fs::File::create(&path).unwrap();
        let path_text = path.to_str().unwrap();
        files(&provider, &[path_text]);

        assert_eq!(file_detail(&provider), [Block::Code(path_text.into())]);
    }

    #[test]
    fn deleted_image_file_falls_back_to_path() {
        let dir = TempDir::new("clipboard-deleted-png");
        let provider = provider_with(&dir, &[]);
        let path = dir.0.join("deleted.png");
        std::fs::File::create(&path).unwrap();
        let path_text = path.to_str().unwrap();
        files(&provider, &[path_text]);
        assert!(matches!(file_detail(&provider)[0], Block::Image(_)));

        std::fs::remove_file(&path).unwrap();
        assert_eq!(file_detail(&provider), [Block::Code(path_text.into())]);
    }

    #[test]
    fn copied_files_show_first_available_image_and_all_paths() {
        let dir = TempDir::new("clipboard-multiple-files");
        let provider = provider_with(&dir, &[]);
        let text = dir.0.join("copied.txt");
        let missing = dir.0.join("missing.gif");
        let directory = dir.0.join("folder.png");
        let first = dir.0.join("first.jpg");
        let second = dir.0.join("second.webp");
        std::fs::File::create(&text).unwrap();
        std::fs::create_dir(&directory).unwrap();
        std::fs::File::create(&first).unwrap();
        std::fs::File::create(&second).unwrap();
        let paths = [&text, &missing, &directory, &first, &second].map(|p| p.to_str().unwrap());
        files(&provider, &paths);

        assert_eq!(
            file_detail(&provider),
            [Block::Image(first.clone()), Block::Code(paths.join("\n"))]
        );
    }

    #[test]
    fn clipboard_reload_finds_images_beyond_the_path_list_preview() {
        let dir = TempDir::new("clipboard-long-file-list");
        let provider = provider_with(&dir, &[]);
        let path = dir.0.join("last.tiff");
        std::fs::File::create(&path).unwrap();
        let mut paths = vec!["/a/long/path/to/a/document.txt"; PREVIEW_CHARS / 4];
        paths.push(path.to_str().unwrap());
        files(&provider, &paths);
        drop(provider);
        let reloaded = provider_with(&dir, &[]);

        assert_eq!(file_detail(&reloaded).first(), Some(&Block::Image(path)));
    }

    #[test]
    fn missing_originals_are_named_before_anything_is_pasted() {
        // 历史里只有路径：原文件没了还照写剪贴板，用户贴出来的是空的或一段路径文字，不知道为什么。
        let dir = TempDir::new("missing-files");
        let provider = provider_with(&dir, &[]);
        let kept = dir.0.join("kept.zip");
        let moved = dir.0.join("moved.zip");
        let link = dir.0.join("dangling-link");
        std::fs::write(&kept, b"x").unwrap();
        std::fs::write(&moved, b"x").unwrap();
        // 复制的是链接本身：目标不在也能照样放回去。
        std::os::unix::fs::symlink(dir.0.join("nowhere"), &link).unwrap();
        files(&provider, &[&kept, &moved, &link].map(|path| path.to_str().unwrap()));
        let id = provider.inner.index.read().unwrap()[0].id;
        let missing = |mode| provider.inner.missing_files(id, mode).unwrap();
        assert!(missing(PasteMode::Paste).missing.is_empty());

        std::fs::remove_file(&moved).unwrap();
        for mode in [PasteMode::Paste, PasteMode::Recopy, PasteMode::Copy] {
            let gone = missing(mode);
            assert_eq!((gone.total, gone.missing), (3, vec![moved.clone()]), "{mode:?}");
        }
        // 用户明确要路径文字时，文件在不在无所谓。
        assert!(missing(PasteMode::PlainText).missing.is_empty());

        let detail = missing_files_detail(&missing(PasteMode::Paste));
        assert_eq!(detail.title, "3 个文件里有 1 个已不在");
        assert!(
            detail.blocks.contains(&Block::Code(moved.to_str().unwrap().into())),
            "要列出是哪一个：{:?}",
            detail.blocks
        );
    }

    #[test]
    fn files_and_links_get_their_own_icons_and_actions() {
        let dir = TempDir::new("files");
        let provider = provider_with(
            &dir,
            &["github.com/zed-industries/zed", "git rebase -i HEAD~3"],
        );
        files(&provider, &["/tmp/a.txt", "/tmp/b.txt"]);
        let items = provider.query_scoped("", "全部");
        let by_title = |title: &str| items.iter().find(|i| i.title == title).unwrap();

        let files = by_title("a.txt 等 2 个文件");
        assert!(files.subtitle.ends_with("· 2 个文件"), "{}", files.subtitle);
        assert_eq!(
            files.icon,
            Icon::Symbol {
                name: "files",
                tint: Tint::Gray
            }
        );
        assert!(files.actions.iter().any(|a| a.title == "在访达中显示"));

        let link = by_title("github.com/zed-industries/zed");
        assert_eq!(
            link.icon,
            Icon::Symbol {
                name: "link",
                tint: Tint::Gray
            }
        );
        assert!(link.actions.iter().any(|a| a.title == "在浏览器中打开"));

        let command = by_title("git rebase -i HEAD~3");
        assert_eq!(
            command.detail.as_ref().unwrap().blocks[0],
            Block::Code("git rebase -i HEAD~3".into())
        );
    }

    #[test]
    fn delete_removes_from_store_and_index() {
        // ⌘⌫ 删除要真的从库里删：只从列表隐藏的话，重启后又冒出来，敏感内容也还在磁盘上。
        let dir = TempDir::new("delete");
        let provider = provider_with(&dir, &["keep", "drop me"]);
        let item = provider
            .query_scoped("drop", "全部")
            .into_iter()
            .next()
            .unwrap();
        let delete = item.actions.iter().find(|a| a.title == "删除").unwrap();
        // 删除后面板原地刷新（keep_open），不再先隐藏再重开、也不清空查询。
        assert!(delete.action.keeps_open());
        assert_eq!(delete.action.run().unwrap(), Outcome::Done);
        assert_eq!(titles(&provider.query_scoped("", "全部")), ["keep"]);
        let store = Store::open(&dir.0).unwrap();
        let left: Vec<String> = store
            .load_all(100)
            .unwrap()
            .into_iter()
            .map(|e| e.content)
            .collect();
        assert_eq!(left, ["keep"]);
        // 再删一次要报错，而不是静默成功。
        assert!(delete.action.run().is_err());
    }

    #[test]
    fn retention_prunes_index_and_store() {
        // 保留天数到期的条目要同时从搜索结果和磁盘消失；未超预算时 None 跳过清理。
        let dir = TempDir::new("retention");
        let provider = provider_with(&dir, &[]);
        {
            let mut guard = provider.inner.store.lock().unwrap();
            let store = guard.as_mut().unwrap();
            let old = now_ms() - 10 * 86_400_000;
            let (entry, _) = store
                .add(NewClip::Text("ancient".into()), None, old)
                .unwrap();
            provider.inner.move_to_front(&entry, None);
        }
        provider
            .inner
            .record(NewClip::Text("fresh".into()), None)
            .unwrap();

        let forever = ClipboardConfig::default();
        assert_eq!(retention_cutoff(&forever, 1_000), None);
        assert_eq!(provider.inner.prune(&forever).unwrap(), 0);
        let legacy = ClipboardConfig {
            retention_days: Some(1),
            ..ClipboardConfig::default()
        };
        assert_eq!(retention_cutoff(&legacy, 4 * DAY_MS), Some(DAY_MS));

        let week = ClipboardConfig {
            retention_days: Some(7),
            ..ClipboardConfig::default()
        };
        assert_eq!(retention_cutoff(&week, 8 * 86_400_000), Some(86_400_000));
        assert_eq!(provider.inner.prune(&week).unwrap(), 1);
        assert_eq!(titles(&provider.query_scoped("", "全部")), ["fresh"]);
        assert_eq!(Store::open(&dir.0).unwrap().load_all(10).unwrap().len(), 1);
    }

    #[test]
    fn pinned_items_list_first_and_survive_retention() {
        // 置顶是给常用内容的：浏览时要一眼看到（排在今天的新记录前面），过期清理也不能删它。
        let dir = TempDir::new("pinned");
        let provider = provider_with(&dir, &[]);
        {
            let mut guard = provider.inner.store.lock().unwrap();
            let store = guard.as_mut().unwrap();
            let old = now_ms() - 10 * 86_400_000;
            let (entry, _) = store.add(NewClip::Text("ancient".into()), None, old).unwrap();
            provider.inner.move_to_front(&entry, None);
        }
        provider.inner.record(NewClip::Text("fresh".into()), None).unwrap();
        let ancient = provider
            .query_scoped("", "全部")
            .into_iter()
            .find(|item| item.title == "ancient")
            .unwrap();
        let pin = ancient.actions.iter().find(|a| a.title == "置顶").unwrap();
        pin.action.run().unwrap();
        let items = provider.query_scoped("", "全部");
        assert_eq!(titles(&items), ["ancient", "fresh"]);
        assert_eq!(items[0].badge, "置顶");
        assert!(items[0].actions.iter().any(|a| a.title == "取消置顶"));

        let week = ClipboardConfig {
            retention_days: Some(7),
            ..ClipboardConfig::default()
        };
        assert_eq!(provider.inner.prune(&week).unwrap(), 0);
        assert_eq!(titles(&provider.query_scoped("", "全部")), ["ancient", "fresh"]);
    }

    #[test]
    fn sequence_paste_goes_oldest_first_and_skips_images_and_pins() {
        // 合并粘贴模拟「依次粘贴刚才复制的几段」：顺序必须是复制的先后，图片没法拼进文字，置顶条目不属于这段时间。
        let dir = TempDir::new("sequence");
        let provider = provider_with(&dir, &["one", "two"]);
        png(&provider, b"img", 1, 1, None);
        provider.inner.record(NewClip::Text("three".into()), None).unwrap();
        let index = provider.inner.index.read().unwrap().clone();
        let id_of = |title: &str| index.iter().find(|i| i.title == title).unwrap().id;
        assert_eq!(
            sequence_ids(&index, id_of("one")).unwrap(),
            [id_of("one"), id_of("two"), id_of("three")]
        );
        assert_eq!(sequence_ids(&index, id_of("three")).unwrap(), [id_of("three")]);
        assert!(sequence_ids(&index, 9999).is_none());
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    #[test]
    fn an_empty_clipboard_says_why_and_where_to_go() {
        // 以前 720×520 的面板只有左上角一句「没有结果」：关了记录和没复制过看起来一样，回车也没反应。
        let off = empty_state(false);
        assert_eq!(off.title, "剪贴板历史已关闭");
        let on = empty_state(true);
        assert_ne!(on.title, off.title, "两种原因要分得开");
        for item in [&off, &on] {
            assert!(matches!(
                item.action.run(),
                Ok(Outcome::OpenSettingsPage(crate::settings::Page::Clipboard))
            ));
            assert!(item.detail.is_some(), "右侧详情区不能空着");
        }
        // 有记录但没搜到、筛选没命中：那是「没有匹配」，不能冒出「还没有记录」。
        let dir = TempDir::new("emptystate");
        let provider = provider_with(&dir, &["hello"]);
        assert!(provider.query_scoped("zzz", "全部").is_empty());
        assert!(provider.query_scoped("", "图片").is_empty());
        assert_eq!(ids(&provider.query_scoped("", "全部")).len(), 1);
        assert_ne!(ids(&provider.query_scoped("", "全部")), ["clipboard:empty"]);
    }

    #[test]
    fn clear_empties_store_and_index() {
        // 设置里的「清空全部历史」：面板上必须同时清空，不能等重启。
        let dir = TempDir::new("clearall");
        let provider = provider_with(&dir, &["a", "b"]);
        assert_eq!(provider.inner.clear().unwrap(), 2);
        assert_eq!(ids(&provider.query_scoped("", "全部")), ["clipboard:empty"]);
        assert_eq!(provider.scope().unwrap().placeholder, "搜索 0 条记录");
    }

    #[test]
    fn autopaste_env_overrides_config() {
        // 环境变量是端到端测试的保险：设成 0 时无论配置如何都不能往前台 App 里贴。
        let on = ClipboardConfig::default();
        let off = ClipboardConfig {
            auto_paste: false,
            ..ClipboardConfig::default()
        };
        assert!(autopaste_wanted(&on, None));
        assert!(!autopaste_wanted(&off, None));
        assert!(!autopaste_wanted(&on, Some("0")));
        assert!(autopaste_wanted(&off, Some("1")));
        assert!(autopaste_wanted(&on, Some("garbage")));
    }

    #[test]
    fn missing_accessibility_is_reported_not_silently_copied() {
        // 用户要粘贴、却没有辅助功能权限时，系统会把模拟的 ⌘V 静默丢掉：以前这里悄悄只复制，
        // 用户只看到「剪贴板换了、没粘贴」。现在必须单独走「说明 + 授权入口」这一支。
        assert_eq!(after_copy(true, true), AfterCopy::Paste);
        assert_eq!(after_copy(true, false), AfterCopy::NeedsAccessibility);
        // 用户只想复制（「复制」操作或关了自动粘贴）时，有没有权限都不该打扰。
        assert_eq!(after_copy(false, true), AfterCopy::Done);
        assert_eq!(after_copy(false, false), AfterCopy::Done);
        let detail = accessibility_detail();
        assert!(
            detail
                .actions
                .first()
                .is_some_and(|action| action.title == tr("打开辅助功能设置", "Open Accessibility Settings")),
            "第一个操作（回车）要直达辅助功能设置"
        );
    }

    #[test]
    fn suggestion_enters_clipboard_scope() {
        // 首页「快捷命令」的入口：回车进入剪贴板范围，而不是执行某条历史。
        let provider = Clipboard::new();
        let items = provider.suggestions();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.badge, commands_section());
        assert!(item.score < 800);
        // 键帽只显示真正生效的全局快捷键（冲突未生效、被清除时按不出来）；单测里没有注册任何热键。
        assert!(item.accessories.is_empty(), "{:?}", item.accessories);
        assert_eq!(item.action.run().unwrap(), Outcome::EnterScope("clipboard".into()));
    }

    #[test]
    fn symbol_icons_exist_in_bundled_assets() {
        // 图标名拼错时界面只会画一个空白方块，不会报错；这里把用到的名字逐个对一遍资源包。
        use gpui_kit::AssetSource as _;
        for name in [
            "clipboard-list",
            "text-align-start",
            "link",
            "square-terminal",
            "file",
            "files",
            "image",
        ] {
            let path = format!("icons/{name}.svg");
            assert!(
                gpui_kit::assets::AllAssets.load(&path).unwrap().is_some(),
                "缺少图标 {path}"
            );
        }
    }

    #[test]
    fn query_is_fast_on_large_history() {
        // query 在每次按键时同步调用，十万条历史下也要毫秒级。
        let dir = TempDir::new("perf");
        let provider = provider_with(&dir, &[]);
        {
            let mut index = provider.inner.index.write().unwrap();
            for i in 0..100_000 {
                let content = format!(
                    "第 {i} 条剪贴板记录 some english words for realism {}\nsecond line",
                    i * 7919
                );
                index.push(Indexed::new(
                    &Entry {
                        id: i,
                        kind: Kind::Text,
                        chars: content.chars().count(),
                        content,
                        width: 0,
                        height: 0,
                        source: None,
                        copied_at_ms: 0,
                        seq: i,
                        pinned: false,
                    },
                    None,
                ));
            }
        }
        // NSWorkspace / 辅助功能查询第一次调用有上百毫秒的一次性初始化（`start` 里预热），
        // 这里测的是每次按键的稳态耗时。
        let _ = View::now();
        for (query, scoped) in [
            ("", true),
            ("realism", true),
            ("99999", true),
            ("不存在的内容", true),
            ("words for", false),
        ] {
            let started = std::time::Instant::now();
            let items = if scoped {
                provider.query_scoped(query, "全部")
            } else {
                provider.query(query)
            };
            let elapsed = started.elapsed();
            eprintln!(
                "100k 条历史 query({query:?}, scoped={scoped}) → {} 条，{elapsed:?}",
                items.len()
            );
            assert!(
                elapsed < Duration::from_millis(100),
                "{query:?} 耗时 {elapsed:?}"
            );
        }
    }

    #[test]
    fn titles_for_each_kind() {
        let entry = |kind, content: &str| Entry {
            id: 1,
            kind,
            content: content.into(),
            chars: content.chars().count(),
            width: 0,
            height: 0,
            source: None,
            copied_at_ms: 0,
            seq: 1,
            pinned: false,
        };
        let title =
            |kind, content: &str| Indexed::new(&entry(kind, content), None).title_in(Lang::Zh);
        assert_eq!(title(Kind::Text, "\n  第一行  \n第二行"), "第一行");
        assert_eq!(title(Kind::Text, " \n "), "（空白）");
        assert_eq!(
            title(Kind::Text, &"字".repeat(100)),
            format!("{}…", "字".repeat(TITLE_CHARS))
        );
        assert_eq!(title(Kind::Files, "/a/b/报告.pdf"), "报告.pdf");
        assert_eq!(
            title(Kind::Files, "/a/x.txt\n/a/y.txt"),
            "x.txt 等 2 个文件"
        );
    }

    #[test]
    fn english_ui_labels_filters_and_days_while_search_stays_the_same() {
        // 英文界面：分组（Today）、筛选名、动作名、标题都要是英文；
        // 筛选名会原样传回，进入范围后切了语言，中英两种名字都得认，否则筛选失效。
        // 搜索与界面语言无关：中文内容照样能搜到，图片在英文界面下按 image 也能搜到。
        let dir = TempDir::new("english");
        let provider = provider_with(&dir, &["会议改到周四下午三点"]);
        png(&provider, b"\x89PNG en", 640, 220, None);
        files(&provider, &["/tmp/a.txt", "/tmp/b.txt"]);
        crate::i18n::with_lang(Lang::En, || {
            let scope = provider.scope().unwrap();
            assert_eq!(scope.label, "Clipboard");
            assert_eq!(scope.filters, ["All", "Text", "Images", "Files"]);
            assert_eq!(scope.placeholder, "Search 3 items");

            let items = provider.query_scoped("", "All");
            assert_eq!(items.len(), 3);
            assert!(items.iter().all(|item| item.badge == "Today"));
            let image = &provider.query_scoped("", "Images")[0];
            assert_eq!(image.title, "Image 640 × 220");
            assert_eq!(image.subtitle, "Unknown source · Just now");
            // 进入范围时还是中文，筛选名「图片」原样传回来。
            assert_eq!(
                titles(&provider.query_scoped("", "图片")),
                ["Image 640 × 220"]
            );
            assert_eq!(
                titles(&provider.query_scoped("", "Files")),
                ["a.txt and 1 more"]
            );

            let found = provider.query_scoped("周四", "All");
            assert_eq!(titles(&found), ["会议改到周四下午三点"]);
            assert_eq!(found[0].badge, "Clipboard");
            let actions: Vec<&str> = found[0].actions.iter().map(|a| a.title.as_str()).collect();
            assert_eq!(
                actions,
                [
                    "Copy",
                    "Paste as Plain Text",
                    "Pin",
                    "Paste Through Latest in Copy Order",
                    "Delete"
                ]
            );
            assert_eq!(
                titles(&provider.query_scoped("image", "All")),
                ["Image 640 × 220"]
            );
            assert_eq!(
                titles(&provider.query_scoped("图片", "All")),
                ["Image 640 × 220"]
            );
        });
        // 中文界面下用英文筛选名（语言从英文切回中文时）也要生效。
        assert_eq!(
            titles(&provider.query_scoped("", "Images")),
            ["图片 640 × 220"]
        );
    }
}
