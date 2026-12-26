//! 匿名使用统计（Umami）与崩溃 / 错误报告（Sentry）。
//!
//! - 设置 › 通用 › 「匿名使用统计与崩溃报告」关掉后两者都不发：每次发送前现读配置，改了立即生效。
//! - 只发枚举、版本号、布尔：功能名是内置 provider 的 id（插件统一记作 `plugins`），
//!   不发查询词、文件名、剪贴板或译文内容；错误里的家目录换成 `~`。
//! - 开发构建默认不发；`HELMP_TELEMETRY=1` 强制打开，`=0` 强制关闭。
//!   图形自检（`HELMP_SELF_TEST*`）与演练模式（`HELMP_DRY_RUN`，e2e 用）一律不发，`=1` 也不行；
//!   换了数据目录（`HELMP_DATA_DIR`）的运行默认不发，`=1` 强制打开时记作 development，不混进正式数据；
//!   单测（`cfg(test)`）一律不发。
//! - Sentry DSN 构建期从环境变量 `SENTRY_DSN_HELMP` 注入，没有就不初始化 Sentry（Umami 照常）。

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const UMAMI_URL: &str = "https://a.hweb.peterchen97.cn/api/send";
/// Umami 后台的 website「Helmp」（落地页用同一个）。
const UMAMI_WEBSITE: &str = "202fc4e3-a6c6-46d8-8517-faf1f867822f";
const SENTRY_DSN: Option<&str> = option_env!("SENTRY_DSN_HELMP");
const TIMEOUT: Duration = Duration::from_secs(10);

/// 记「功能使用」时认的 provider id：结果项 id 的前缀（`<provider>:…`）不在表里就记作 `other`，
/// 保证上报的只会是这些枚举值。新增内置 provider 时补上（单测会提醒）。
const PROVIDERS: [&str; 25] = [
    "builtin",
    "calculator",
    "system",
    "apps",
    "screenshot",
    "clipboard",
    "scripts",
    "plugins",
    "mcp",
    "agents",
    "translate",
    "processes",
    "window",
    "snippets",
    "notes",
    "websearch",
    "files",
    "settings-panes",
    "toggles",
    "bookmarks",
    "dictionary",
    "time",
    "devtools",
    "emoji",
    "color",
];

pub fn release() -> String {
    format!("helmp@{}", env!("CARGO_PKG_VERSION"))
}

/// 这次运行允许上报时的 environment；构建类型或环境变量不允许时为 None。
fn environment() -> Option<&'static str> {
    // 单测一律不发：交付命令是 `cargo test --release`，不算开发构建，也没人给单测设 HELMP_DRY_RUN。
    if cfg!(test) {
        return None;
    }
    let self_test = std::env::vars_os().any(|(name, _)| {
        let name = name.to_string_lossy();
        name.starts_with("HELMP_SELF_TEST") || name == "HELMP_MENU_SELF_TEST"
    });
    environment_for(Run {
        forced: std::env::var("HELMP_TELEMETRY").ok().as_deref(),
        dev: cfg!(debug_assertions),
        rehearsal: self_test || crate::effects::dry_run(),
        custom_data_dir: std::env::var_os("HELMP_DATA_DIR").is_some(),
    })
}

/// [`environment`] 的输入：这次运行是怎么起来的。
struct Run<'a> {
    /// `HELMP_TELEMETRY` 的值。
    forced: Option<&'a str>,
    /// 开发构建。
    dev: bool,
    /// 图形自检或演练模式：测试在跑，不是用户在用。
    rehearsal: bool,
    /// 用 `HELMP_DATA_DIR` 换了数据目录：开发或测试时的隔离运行。
    custom_data_dir: bool,
}

fn environment_for(run: Run) -> Option<&'static str> {
    // 自检和演练是测试在跑：开发机上导出过 `HELMP_TELEMETRY=1` 也不能让 release 包的测试往正式环境发
    // （HELMP-1 / HELMP-2 就是这么来的）。
    if run.forced == Some("0") || run.rehearsal {
        return None;
    }
    let isolated = run.dev || run.custom_data_dir;
    match (run.forced, isolated) {
        (Some("1"), true) => Some("development"),
        (_, true) => None,
        (_, false) => Some("production"),
    }
}

/// 现在能不能发：构建 / 环境允许，且用户没在设置里关掉。
pub fn enabled() -> bool {
    environment().is_some() && crate::config::get().general.telemetry
}

/// 初始化 Sentry（未捕获 panic 自动上报）。返回的 guard 要活到进程结束，drop 时把队列发完。
pub fn init() -> Option<sentry::ClientInitGuard> {
    let environment = environment()?;
    let dsn = SENTRY_DSN.filter(|dsn| !dsn.is_empty())?;
    let mut options = sentry::ClientOptions::default();
    options.release = Some(release().into());
    options.environment = Some(environment.into());
    options.send_default_pii = false;
    options.before_send = Some(Arc::new(|event| {
        // 这里在上报路径上（包括 panic 钩子里）：`config::get` 不会 panic，见它的注释。
        crate::config::get()
            .general
            .telemetry
            .then(|| scrub(event, &home()))
    }));
    Some(sentry::init((dsn, options)))
}

/// 把一个处理过的错误报给 Sentry。`place` 是固定的位置名（如 `history.save`），作为标题与标签。
pub fn report(place: &'static str, err: &anyhow::Error) {
    report_at(place, err, sentry::Level::Error);
}

/// 同 [`report`]，但指定级别：系统已自愈、不影响使用的自诊断报 `Warning`，不在错误列表里每天刷屏。
pub fn report_at(place: &'static str, err: &anyhow::Error, level: sentry::Level) {
    let mut event = sentry::event_from_error::<dyn std::error::Error>(err.as_ref());
    event.level = level;
    event.message = Some(format!("{place}: {err:#}"));
    event.tags.insert("place".into(), place.into());
    // 标题用位置名（anyhow 的类型名都是 `Error`，看不出是哪里）；附上调用处的堆栈
    // （发版时上传了 dSYM，Sentry 端符号化）。
    if let Some(exception) = event.exception.values.last_mut() {
        exception.ty = place.into();
        exception.stacktrace = sentry::integrations::backtrace::current_stacktrace();
    }
    sentry::capture_event(event);
}

/// 等待队列里的事件发出（马上就要退出时调用）。
pub fn flush() {
    if let Some(client) = sentry::Hub::current().client() {
        client.flush(Some(Duration::from_secs(3)));
    }
}

/// 图形界面启动：记一次 `launch`；版本号比上次运行时新，再记一次 `update_installed`。
pub fn launched() {
    let previous = match state::swap_version(env!("CARGO_PKG_VERSION")) {
        Ok(previous) => previous,
        Err(err) => {
            eprintln!("helmp: 读写统计状态失败：{err:#}");
            report("telemetry.state", &err);
            None
        }
    };
    track("launch", json!({}));
    if let Some(from) = previous.filter(|from| from != env!("CARGO_PKG_VERSION")) {
        track("update_installed", json!({ "from": from }));
    }
}

/// 用户执行了一个结果项：按它所属的 provider 记 `use_<provider>`。
pub fn used(provider: &str) {
    track(&format!("use_{}", known_provider(provider)), json!({}));
}

/// 便签只上报固定操作枚举，不接收正文或便签标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteEvent {
    Created,
    Docked,
    Deleted,
}

impl NoteEvent {
    fn name(self) -> &'static str {
        match self {
            Self::Created => "note_create",
            Self::Docked => "note_dock",
            Self::Deleted => "note_delete",
        }
    }
}

pub fn note(event: NoteEvent) {
    track(event.name(), json!({}));
}

/// 拖把手改了便签大小：只发宽度档位（`s` ≤ 300 / `m` ≤ 460 / `l`），不发正文。
pub fn note_resized(width: f64) {
    track("note_resized", json!({ "size": note_size_bucket(width) }));
}

/// 编辑完一张便签、正文里用到了 Markdown：只发用到的语法类别（如 `bold+task`），不发正文。
pub fn note_markdown_used(kinds: &[&'static str]) {
    track("note_markdown_used", json!({ "kinds": kinds.join("+") }));
}

fn note_size_bucket(width: f64) -> &'static str {
    if width <= 300.0 {
        "s"
    } else if width <= 460.0 {
        "m"
    } else {
        "l"
    }
}

/// 这次唤起后根搜索第一次出现结果（CARM-862，面板从一行长高）：Umami 记 `panel_expand`，
/// 只带结果数档位（`1-3` / `4-8` / `9+`），不带搜索词。
pub fn panel_expanded(results: usize) {
    track("panel_expand", json!({ "results": results_bucket(results) }));
}

/// 主搜索里按 Tab 调出了扩展列表（没有选中项可进时）：Umami 记 `extensions_browse`，
/// 只带当时是空输入还是「这个输入没有结果」，不带搜索词。
pub fn extensions_browsed(blank_query: bool) {
    track(
        "extensions_browse",
        json!({ "from": if blank_query { "empty" } else { "no_results" } }),
    );
}

fn results_bucket(results: usize) -> &'static str {
    match results {
        0..=3 => "1-3",
        4..=8 => "4-8",
        _ => "9+",
    }
}

/// 面板改高度失败或尺寸异常（CARM-862）：Sentry 记 `panel.resize`，只带期望高度和实际高度。
/// 一次运行最多报 10 次（同一台机器上出问题时每次打字都会触发）。
pub fn panel_resize_failed(detail: &str) {
    static REPORTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    eprintln!("helmp: 面板改高度失败：{detail}");
    if REPORTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 10 {
        return;
    }
    report_at("panel.resize", &anyhow::anyhow!("面板改高度失败：{detail}"), sentry::Level::Warning);
}

/// 面板唤起后没拿到键盘（CARM-340，见 `panel::verify_focus`）：Umami 记 `panel_focus_fallback`。
/// 只带核对结果、范围所属的内置 provider（见 [`scope_label`]）和焦点状态（key / 激活 / 前台 App 的 bundle id），
/// 不带搜索词与剪贴板内容。
/// 一次运行最多报 20 次，免得某台机器上每次唤起都被拒时刷屏。
/// 已自愈（`Recovered`）是系统偶尔不让 Helmp 到前台的预期状态，只记 breadcrumb，不再以 warning 建 Sentry issue；
/// 退回后仍拿不到键盘（`Lost`）用户就打不了字，仍报 error（CARM-1004）；
/// 但前台是锁屏 / 登录窗口或系统授权框（`SystemFront`）时键盘本就归系统，只记 breadcrumb（CARM-1052）。
pub fn panel_focus_failed(check: crate::panel::FocusCheck, scope: Option<&str>, state: &str) {
    static REPORTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let recovered = check == crate::panel::FocusCheck::Recovered;
    let scope = scope_label(scope);
    eprintln!("helmp: 面板唤起后没拿到键盘（recovered={recovered} scope={scope} {state}）");
    if REPORTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 20 {
        return;
    }
    match panel_focus_level(check) {
        Some(level) => {
            let err = anyhow::anyhow!("唤起后面板不是 key window：recovered={recovered} scope={scope} {state}");
            report_at("panel.not_key", &err, level);
        }
        None => breadcrumb(
            "panel.not_key",
            format!("recovered={recovered} scope={scope} {state}"),
        ),
    }
    track(
        "panel_focus_fallback",
        json!({ "recovered": recovered, "scope": scope }),
    );
}

/// `panel.not_key` 的级别（CARM-494 / CARM-1004 / CARM-1052）：已自愈（`Recovered`）、正常（`Ok`）
/// 和键盘归系统（`SystemFront`，锁屏 / 授权框在前台）不建 issue，返回 None；
/// 退回后仍拿不到键盘（`Lost`）才是真问题，仍记 error。
fn panel_focus_level(check: crate::panel::FocusCheck) -> Option<sentry::Level> {
    match check {
        crate::panel::FocusCheck::Lost => Some(sentry::Level::Error),
        crate::panel::FocusCheck::Ok
        | crate::panel::FocusCheck::Recovered
        | crate::panel::FocusCheck::SystemFront => None,
    }
}

/// 记一条 breadcrumb：只随之后真正上报的事件带上，自己不会建 Sentry issue。
/// 用于 App 主动上报的预期状态，避免每天在错误列表里刷屏。
fn breadcrumb(place: &'static str, detail: String) {
    sentry::add_breadcrumb(sentry::Breadcrumb {
        category: Some("telemetry".into()),
        level: sentry::Level::Info,
        message: Some(format!("{place}: {detail}")),
        ..Default::default()
    });
}

/// 截图 / 录屏时没有录屏权限，改走「提示去授权」分支：这是用户尚未授权的预期状态，
/// 只记 breadcrumb 和 Umami `capture_permission`，不再以 error 建 Sentry issue（CARM-1004）。
pub fn capture_permission_missing() {
    breadcrumb("capture.permission", "没有录屏权限，截图键改为提示去授权".into());
    track("capture_permission", json!({}));
}

/// 一条全局快捷键被别的 App 独占、没注册上（之后每 3 秒重试，对方让出就接管）：这是对方占着的预期状态，
/// 只记 breadcrumb 和 Umami `hotkey_taken`。只带快捷键位名（如 `screenshot-capture`），
/// 同一条从「生效」变成「被占」只记一次，重试不重复记。
pub fn hotkey_taken(slot: &'static str) {
    breadcrumb("hotkey.taken", format!("{slot} 被其他 App 独占，等它让出"));
    track("hotkey_taken", json!({ "slot": slot }));
}

/// 被占的全局快捷键在对方让出后重试注册上了：Umami 记 `hotkey_recovered`，只带快捷键位名。
pub fn hotkey_recovered(slot: &'static str) {
    breadcrumb("hotkey.recovered", format!("{slot} 已接管"));
    track("hotkey_recovered", json!({ "slot": slot }));
}

/// 「开机时自动启动」开着，系统登录项却没启用（启动时查一次）：Umami 记 `login_item_inactive`，只带状态短名。
pub fn login_item_inactive(status: &'static str) {
    breadcrumb("login_item.inactive", format!("系统登录项状态 {status}"));
    track("login_item_inactive", json!({ "status": status }));
}

/// 从剪贴板历史写回一条文本或文件：`mode` 为 `paste` / `copy` / `plain_text`，`formats` 是一起写回的富文本种类
/// （来自固定表的短名，如 `rtf+html`；没有为 `plain`），文件固定为 `files`。只发这两个枚举，不发内容和路径。
pub fn clipboard_paste(mode: &'static str, formats: &[&'static str]) {
    let formats = if formats.is_empty() {
        "plain".to_string()
    } else {
        formats.join("+")
    };
    track(
        "clipboard_paste",
        json!({ "mode": mode, "formats": formats }),
    );
}

/// 从剪贴板历史取文件时原文件已经不在（移动、改名或删除），没有写剪贴板：这是使用中的正常情况，
/// 只记 breadcrumb 和 Umami `clipboard_files_missing`。只带操作方式和是不是全部都不在，不带文件名、路径和个数。
pub fn clipboard_files_missing(mode: &'static str, all: bool) {
    breadcrumb("clipboard.files_missing", format!("mode={mode} all={all}"));
    track("clipboard_files_missing", json!({ "mode": mode, "all": all }));
}

/// 从插件中心或自定义插件源装好 / 更新了一个插件：只发源的类型和是否更新，不发插件 id 和地址。
pub fn plugin_installed(custom: bool, update: bool) {
    track(
        "plugin_install",
        json!({ "source": if custom { "custom" } else { "public" }, "update": update }),
    );
}

/// App 切换条切换了一次 App。`source` 是 running / dock / pinned，`by` 是 key / click，
/// `shown` 是切换条上有几个 App。不发 App 名和路径。
pub fn app_switcher_open(source: &'static str, by: &'static str, shown: usize) {
    track(
        "app_switcher_open",
        json!({ "source": source, "by": by, "shown": shown }),
    );
}

/// 启用了 App 切换条，但 Helmp 没有辅助功能权限（每次启动最多发一次）。
pub fn app_switcher_permission_missing() {
    track("app_switcher_permission", json!({}));
}

/// 从信任的插件源更新的插件只换了内容，没让用户再确认、照常启用。不发插件 id 和地址。
pub fn plugin_trusted_update() {
    track("plugin_trusted_update", json!({}));
}

/// 一次插件更新检查有了结果（有插件更新了或失败了；什么都没变时不发）。`trigger` 是 `scheduled` / `manual`。
/// 不发插件 id、版本和地址。
pub fn plugin_autoupdate(trigger: &'static str, updated: bool, needs_consent: bool, failed: bool) {
    if !updated && !failed {
        return;
    }
    track(
        "plugin_autoupdate",
        json!({ "trigger": trigger, "updated": updated, "needs_consent": needs_consent, "failed": failed }),
    );
}

/// 卸载了一个从插件中心或插件源装的插件：源的类型、是否一并删了数据目录。
pub fn plugin_uninstalled(custom: bool, delete_data: bool) {
    track(
        "plugin_uninstall",
        json!({ "source": if custom { "custom" } else { "public" }, "delete_data": delete_data }),
    );
}

/// 搜索框显示了插件提供的寄语（每天最多一次）：轮换方式、是不是按日期指定的那条。不发插件 id 和文案。
pub fn plugin_greeting_shown(rotation: crate::providers::plugins::manifest::Rotation, dated: bool) {
    use crate::providers::plugins::manifest::Rotation;
    let rotation = match rotation {
        Rotation::Open => "open",
        Rotation::Daily => "daily",
    };
    track(
        "plugin_greeting_shown",
        json!({ "rotation": rotation, "dated": dated }),
    );
}

/// 用户在设置 › 插件里打开 / 关掉某个插件的搜索框寄语。不发插件 id。
pub fn plugin_greeting_toggled(enabled: bool) {
    track("plugin_greeting_toggle", json!({ "enabled": enabled }));
}

/// 插件定时任务跑了一次（每种触发方式、成败组合每天最多一次）：触发方式（interval / daily / date）、
/// 是否成功、是否发了通知、是否超时被杀。不发插件 id、任务名和脚本输出。
pub fn plugin_schedule_run(trigger: &'static str, ok: bool, notified: bool, timed_out: bool) {
    track(
        "plugin_schedule_run",
        json!({ "trigger": trigger, "ok": ok, "notified": notified, "timed_out": timed_out }),
    );
}

/// 用户在设置 › 插件里单独打开 / 停用某个定时任务。不发插件 id 和任务名。
pub fn plugin_schedule_toggled(enabled: bool) {
    track("plugin_schedule_toggle", json!({ "enabled": enabled }));
}

/// 第一次要发通知时向系统请求授权，用户的选择。
pub fn plugin_notification_permission(granted: bool) {
    track("plugin_notification_permission", json!({ "granted": granted }));
}

/// 插件主题生效（每天最多一次）：是不是按日期自动换上的、有没有背景图。不发插件 id 和主题名。
pub fn plugin_theme_applied(dated: bool, image: bool) {
    track(
        "plugin_theme_applied",
        json!({ "dated": dated, "image": image }),
    );
}

/// 用户在「设置 › 外观」里选了主题：`plugin` = 插件提供的，否则是默认配色。不发插件 id。
pub fn plugin_theme_selected(plugin: bool) {
    track("plugin_theme_select", json!({ "plugin": plugin }));
}

/// 打开 / 关掉「按日期自动切换主题」。
pub fn plugin_theme_by_date(enabled: bool) {
    track("plugin_theme_by_date", json!({ "enabled": enabled }));
}

/// 点了「今天不用」（`skip`）或「今天也用」。
pub fn plugin_theme_skip_today(skip: bool) {
    track("plugin_theme_skip_today", json!({ "skip": skip }));
}

/// 设置 › 模型「测试连接」顺带拉了一次模型列表：接口类型（`anthropic` / `openai` / `ollama`）、
/// 是否成功、拉到几个。不发模型名、Base URL 和 Key。
pub fn models_list_fetched(kind: &'static str, ok: bool, count: usize) {
    track(
        "models_list_fetched",
        json!({ "kind": kind, "ok": ok, "count": count }),
    );
}

/// 从拉到的模型列表里选了一个填进模型名：只发接口类型，不发模型名。
pub fn model_picked_from_list(kind: &'static str) {
    track("model_picked_from_list", json!({ "kind": kind }));
}

/// 插件源的增删：`via` 是入口（`settings` / `cli`），`auth` 是否带鉴权。不发名字和地址。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceEvent {
    Added { via: &'static str, auth: bool, trusted: bool },
    Removed,
    TokenChanged,
    /// 用户在设置里打开 / 关掉了「信任它的更新」。
    TrustChanged { trusted: bool },
}

pub fn plugin_source(event: SourceEvent) {
    match event {
        SourceEvent::Added { via, auth, trusted } => track(
            "plugin_source_add",
            json!({ "via": via, "auth": auth, "trusted": trusted }),
        ),
        SourceEvent::Removed => track("plugin_source_remove", json!({})),
        SourceEvent::TokenChanged => track("plugin_source_token", json!({})),
        SourceEvent::TrustChanged { trusted } => {
            track("plugin_source_trust", json!({ "trusted": trusted }))
        }
    }
}

/// 截图上落了一段文字标注：只发字号档位（pt），不发文字内容。
pub fn capture_text_added(size: f64) {
    track("capture_text_add", json!({ "size": size as u32 }));
}

/// 区域录屏开始：`entry` 是入口（`toolbar` 截图工具栏 / `hotkey` 区域录屏快捷键），两个布尔是这次录不录系统声音、麦克风
/// （麦克风没授权时记实际的 false）。
pub fn recording_start(entry: &'static str, system_audio: bool, microphone: bool) {
    track(
        "recording.start",
        json!({ "entry": entry, "system_audio": system_audio, "microphone": microphone }),
    );
}

/// 区域录屏停止：`by` 是怎么停的（`button` / `hotkey` / `esc` / `menubar` / `quit` / `error`），时长只发档位。
pub fn recording_stop(by: &'static str, seconds: u64) {
    track(
        "recording.stop",
        json!({ "by": by, "duration": duration_bucket(seconds) }),
    );
}

/// 录好的 mp4 存下来了（只发时长档位，不发文件名、路径）。
pub fn recording_save(seconds: u64) {
    track("recording.save", json!({ "duration": duration_bucket(seconds) }));
}

/// 录屏时长的档位：只看分布，不发精确秒数。
fn duration_bucket(seconds: u64) -> &'static str {
    match seconds {
        0..10 => "<10s",
        10..60 => "10-60s",
        60..300 => "1-5m",
        300..1800 => "5-30m",
        _ => "30m+",
    }
}

/// 范围 id 在上报里的写法：根搜索记 `root`，其余只留所属的内置 provider。
/// 命令范围的 id 是 `plugins:<插件 id>/<命令>`，原样发出去就把插件名带出了本机。
fn scope_label(scope: Option<&str>) -> &'static str {
    match scope {
        None => "root",
        Some(id) => known_provider(id.split(':').next().unwrap_or(id)),
    }
}

fn known_provider(provider: &str) -> &'static str {
    PROVIDERS
        .iter()
        .find(|id| **id == provider)
        .copied()
        .unwrap_or("other")
}

/// 发一个 Umami 自定义事件（后台线程，失败只记 stderr，不影响使用）。`data` 只放枚举 / 数字 / 布尔。
fn track(name: &str, mut data: Value) {
    if !enabled() {
        return;
    }
    if let Value::Object(map) = &mut data {
        map.insert("version".into(), env!("CARGO_PKG_VERSION").into());
    }
    let body = json!({
        "type": "event",
        "payload": {
            "website": UMAMI_WEBSITE,
            "hostname": "app.helmp",
            "url": "/app",
            "title": "Helmp",
            "language": if crate::i18n::is_en() { "en" } else { "zh-CN" },
            "screen": "",
            "name": name,
            "data": data,
            "id": state::install_id(),
        }
    });
    let name = name.to_string();
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        if let Err(err) = agent
            .post(UMAMI_URL)
            .header("User-Agent", &user_agent())
            .send_json(&body)
        {
            eprintln!("helmp: 统计事件 {name} 发送失败：{err}");
        }
    });
}

/// Umami 把不像浏览器的 User-Agent 当机器人丢掉，并从这里解析出操作系统。
fn user_agent() -> String {
    let macos = crate::updates::macos_version()
        .unwrap_or_else(|| "10.15".into())
        .replace('.', "_");
    format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X {macos}) Helmp/{}",
        env!("CARGO_PKG_VERSION")
    )
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// 去掉事件里可能带出用户信息的部分：主机名、用户；文本和路径里的家目录换成 `~`。
fn scrub(mut event: sentry::protocol::Event<'static>, home: &str) -> sentry::protocol::Event<'static> {
    let clean = |text: &mut String| {
        if home.len() > 1 && text.contains(home) {
            *text = text.replace(home, "~");
        }
    };
    event.server_name = None;
    event.user = None;
    if let Some(message) = &mut event.message {
        clean(message);
    }
    let mut stacktraces = vec![&mut event.stacktrace];
    for exception in &mut event.exception.values {
        if let Some(value) = &mut exception.value {
            clean(value);
        }
        stacktraces.extend([&mut exception.stacktrace, &mut exception.raw_stacktrace]);
    }
    for thread in &mut event.threads.values {
        stacktraces.extend([&mut thread.stacktrace, &mut thread.raw_stacktrace]);
    }
    // 帧里三个字段都可能是带用户名的路径：源文件（filename / abs_path）和所在镜像（package）。
    for frame in stacktraces
        .into_iter()
        .flatten()
        .flat_map(|stacktrace| stacktrace.frames.iter_mut())
    {
        for path in [&mut frame.filename, &mut frame.abs_path, &mut frame.package]
            .into_iter()
            .flatten()
        {
            clean(path);
        }
    }
    // `debug-images` 附上的已加载镜像列表：App 装在 ~/Applications 下时，可执行文件路径带用户名。
    if !event.debug_meta.images.is_empty() {
        use sentry::protocol::DebugImage;
        for image in &mut event.debug_meta.to_mut().images {
            match image {
                DebugImage::Apple(image) => clean(&mut image.name),
                DebugImage::Symbolic(image) => {
                    clean(&mut image.name);
                    if let Some(file) = &mut image.debug_file {
                        clean(file);
                    }
                }
                DebugImage::Wasm(image) => {
                    clean(&mut image.code_file);
                    if let Some(file) = &mut image.debug_file {
                        clean(file);
                    }
                }
                DebugImage::Proguard(_) => {}
            }
        }
    }
    for breadcrumb in &mut event.breadcrumbs.values {
        if let Some(message) = &mut breadcrumb.message {
            clean(message);
        }
    }
    event
}

/// 数据目录里的 `telemetry.json`：匿名安装 ID（随机 UUID，与设备、账号无关）与上次运行的版本号。
mod state {
    use super::*;
    use anyhow::{Context as _, Result};
    use std::sync::{Mutex, OnceLock};

    #[derive(Default, Clone, Serialize, Deserialize)]
    struct State {
        install_id: String,
        last_version: Option<String>,
    }

    fn path() -> Result<std::path::PathBuf> {
        Ok(crate::paths::data_dir()?.join("telemetry.json"))
    }

    fn cached() -> &'static Mutex<Option<State>> {
        static STATE: OnceLock<Mutex<Option<State>>> = OnceLock::new();
        STATE.get_or_init(Default::default)
    }

    fn load() -> Result<State> {
        let path = path()?;
        let mut state: State = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(err) => return Err(err).with_context(|| format!("读取 {}", path.display())),
        };
        if state.install_id.is_empty() {
            state.install_id = uuid::Uuid::new_v4().to_string();
            save(&state)?;
        }
        Ok(state)
    }

    fn save(state: &State) -> Result<()> {
        let path = path()?;
        std::fs::write(&path, serde_json::to_string(state)?)
            .with_context(|| format!("写入 {}", path.display()))
    }

    fn with<R>(f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
        let mut cached = cached().lock().expect("telemetry state poisoned");
        if cached.is_none() {
            *cached = Some(load()?);
        }
        f(cached.as_mut().expect("loaded above"))
    }

    /// 记下本次运行的版本，返回上次运行的版本（第一次运行为 None）。
    pub fn swap_version(current: &str) -> Result<Option<String>> {
        with(|state| {
            let previous = state.last_version.replace(current.to_string());
            if previous.as_deref() != Some(current) {
                save(state)?;
            }
            Ok(previous)
        })
    }

    /// 读不到状态文件时用一个本次运行内固定的临时 ID，统计照常发。
    pub fn install_id() -> String {
        static FALLBACK: OnceLock<String> = OnceLock::new();
        with(|state| Ok(state.install_id.clone()))
            .unwrap_or_else(|_| FALLBACK.get_or_init(|| uuid::Uuid::new_v4().to_string()).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_duration_is_only_a_bucket() {
        // 录屏时长只发档位：能看出大家录多长，又不会拿精确秒数去对人。
        assert_eq!(duration_bucket(0), "<10s");
        assert_eq!(duration_bucket(9), "<10s");
        assert_eq!(duration_bucket(10), "10-60s");
        assert_eq!(duration_bucket(59), "10-60s");
        assert_eq!(duration_bucket(60), "1-5m");
        assert_eq!(duration_bucket(299), "1-5m");
        assert_eq!(duration_bucket(300), "5-30m");
        assert_eq!(duration_bucket(1800), "30m+");
    }

    #[test]
    fn panel_expand_only_sends_a_result_count_bucket() {
        // 只看「展开后一般有几条结果」，不能发精确条数去拼凑用户搜了什么；档位边界与设计稿一致。
        assert_eq!(results_bucket(1), "1-3");
        assert_eq!(results_bucket(3), "1-3");
        assert_eq!(results_bucket(4), "4-8");
        assert_eq!(results_bucket(8), "4-8");
        assert_eq!(results_bucket(9), "9+");
        assert_eq!(results_bucket(500), "9+");
    }

    #[test]
    fn provider_table_matches_registered_providers() {
        // 表里缺了某个 provider，它的使用就全记成 `other`，后台看不出这个功能有没有人用。
        let registered: Vec<&str> = crate::providers::all().iter().map(|p| p.id()).collect();
        let mut table = PROVIDERS.to_vec();
        let mut registered_sorted = registered.clone();
        table.sort_unstable();
        registered_sorted.sort_unstable();
        assert_eq!(table, registered_sorted);
    }

    #[test]
    fn only_known_provider_ids_leave_the_machine() {
        // 上报的名字只能是表里的枚举：别的字符串（误传进来的路径、内容）一律变成 `other`。
        assert_eq!(known_provider("clipboard"), "clipboard");
        assert_eq!(known_provider("settings-panes"), "settings-panes");
        assert_eq!(known_provider("notes"), "notes");
        assert_eq!(known_provider("/Users/alice/secret.txt"), "other");
        assert_eq!(known_provider("我的密码是 123"), "other");
        assert_eq!(known_provider(""), "other");
    }

    #[test]
    fn scope_ids_are_reduced_to_their_builtin_provider() {
        // 隐私说明写的是「不发插件名」：命令范围的 id 带插件 id 和命令名，只能留下 `plugins`。
        assert_eq!(scope_label(None), "root");
        assert_eq!(scope_label(Some("clipboard")), "clipboard");
        assert_eq!(scope_label(Some("screenshot:history")), "screenshot");
        assert_eq!(scope_label(Some("plugins:com.example.diary/write")), "plugins");
        assert_eq!(scope_label(Some("com.example.diary")), "other");
        // 每个内置范围都要认得出来，否则诊断时分不清是哪个范围丢了键盘。
        for provider in crate::providers::all() {
            if let Some(scope) = provider.scope() {
                assert_ne!(scope_label(Some(&scope.id)), "other", "{}", scope.id);
            }
        }
    }

    #[test]
    fn test_runs_never_report_and_isolated_runs_never_report_as_production() {
        // 正式环境的数据只能来自用户真的在用的正式包。
        let run = |forced, dev, rehearsal, custom_data_dir| {
            environment_for(Run { forced, dev, rehearsal, custom_data_dir })
        };
        assert_eq!(run(None, false, false, false), Some("production"));
        assert_eq!(run(Some("1"), false, false, false), Some("production"));
        // 用户或开发者明确关掉。
        assert_eq!(run(Some("0"), false, false, false), None);
        // 自检 / 演练（e2e 跑的是 release 二进制）：强制打开也不发。
        assert_eq!(run(None, false, true, false), None);
        assert_eq!(run(Some("1"), false, true, false), None);
        assert_eq!(run(Some("1"), true, true, true), None);
        // 开发构建、换了数据目录的隔离运行：默认不发，强制打开时也只记作 development。
        assert_eq!(run(None, true, false, false), None);
        assert_eq!(run(None, false, false, true), None);
        assert_eq!(run(Some("1"), true, false, false), Some("development"));
        assert_eq!(run(Some("1"), false, false, true), Some("development"));
    }

    #[test]
    fn panel_focus_level_only_errors_when_keyboard_is_lost() {
        // 已自愈的 panel.not_key 每天都会出现（系统偶尔不让 Helmp 到前台），报 error 会淹没真问题；
        // 退回后仍没键盘是用户真的打不了字，必须留在 error。
        use crate::panel::FocusCheck;
        assert_eq!(panel_focus_level(FocusCheck::Recovered), None);
        assert_eq!(panel_focus_level(FocusCheck::Ok), None);
        assert_eq!(panel_focus_level(FocusCheck::Lost), Some(sentry::Level::Error));
        // 锁屏 / 登录窗口在前台时谁都拿不到键盘（HELMP-6，frontmost=com.apple.loginwindow），不是缺陷。
        assert_eq!(panel_focus_level(FocusCheck::SystemFront), None);
    }

    #[test]
    fn only_lock_screen_and_auth_prompt_count_as_system_keyboard() {
        // 只有系统锁屏 / 授权框能把「拿不到键盘」降级；普通 App 在前台时拿不到仍是 Helmp 的问题，要报 error。
        use crate::panel::system_owns_keyboard;
        assert!(system_owns_keyboard("com.apple.loginwindow"));
        assert!(system_owns_keyboard("com.apple.SecurityAgent"));
        assert!(!system_owns_keyboard("com.apple.finder"));
        assert!(!system_owns_keyboard("com.google.Chrome"));
        assert!(!system_owns_keyboard(""));
    }

    #[test]
    fn note_events_map_to_fixed_names() {
        // 事件名必须稳定，且接口不接受正文，防止便签私密内容进入统计。
        assert_eq!(NoteEvent::Created.name(), "note_create");
        assert_eq!(NoteEvent::Docked.name(), "note_dock");
        assert_eq!(NoteEvent::Deleted.name(), "note_delete");
        // 缩放事件只带宽度档位：默认 280 算小号，拉到上限 640 算大号。
        assert_eq!(note_size_bucket(280.0), "s");
        assert_eq!(note_size_bucket(400.0), "m");
        assert_eq!(note_size_bucket(640.0), "l");
    }

    #[test]
    fn unit_tests_never_report() {
        // 交付命令是 `cargo test --release`：release 构建不算开发构建，单测又不设 HELMP_DRY_RUN，
        // 不单独挡住的话，跑一次测试就会往生产 Umami / Sentry 发事件，把假数据混进真实统计。
        assert_eq!(environment(), None);
        assert!(!enabled());
    }

    #[test]
    fn scrub_hides_home_directory_in_frame_and_image_paths() {
        // App 装在 ~/Applications 下时，堆栈帧的 filename / package 和 debug_meta 里的镜像路径
        // 都是带用户名的可执行文件路径；只换 abs_path 的话用户名照样离开这台机器。
        use sentry::protocol::{DebugImage, DebugMeta, Frame, Stacktrace, SymbolicDebugImage, Thread};
        let exe = "/Users/alice/Applications/Helmp.app/Contents/MacOS/helmp";
        let stacktrace = || {
            Some(Stacktrace {
                frames: vec![Frame {
                    filename: Some("/Users/alice/code/helmp/src/main.rs".into()),
                    abs_path: Some("/Users/alice/code/helmp/src/main.rs".into()),
                    package: Some(exe.into()),
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        let mut event = sentry::protocol::Event {
            stacktrace: stacktrace(),
            debug_meta: std::borrow::Cow::Owned(DebugMeta {
                images: vec![DebugImage::Symbolic(SymbolicDebugImage {
                    name: exe.into(),
                    arch: None,
                    image_addr: 0u64.into(),
                    image_size: 1,
                    image_vmaddr: 0u64.into(),
                    id: Default::default(),
                    code_id: None,
                    debug_file: Some(exe.into()),
                })],
                ..Default::default()
            }),
            ..Default::default()
        };
        event.exception.values.push(sentry::protocol::Exception {
            stacktrace: stacktrace(),
            ..Default::default()
        });
        event.threads.values.push(Thread {
            stacktrace: stacktrace(),
            ..Default::default()
        });
        let event = scrub(event, "/Users/alice");
        let sent = serde_json::to_string(&event).unwrap();
        assert!(!sent.contains("alice"), "用户名还在事件里：{sent}");
        // 路径本身要留着（换成 ~），否则 Sentry 上看不出是哪个文件、哪个镜像。
        assert!(sent.contains("~/Applications/Helmp.app/Contents/MacOS/helmp"));
        assert!(sent.contains("~/code/helmp/src/main.rs"));
    }

    #[test]
    fn scrub_hides_home_directory_and_host() {
        // 错误信息里常带文件路径，路径里有用户名；主机名常是「某某的 MacBook」。
        let mut event = sentry::protocol::Event {
            message: Some("写入 /Users/alice/Library/Application Support/Helmp/history.json".into()),
            server_name: Some("Alices-MacBook".into()),
            ..Default::default()
        };
        event.exception.values.push(sentry::protocol::Exception {
            value: Some("/Users/alice/x: Permission denied".into()),
            ..Default::default()
        });
        let event = scrub(event, "/Users/alice");
        assert_eq!(
            event.message.as_deref(),
            Some("写入 ~/Library/Application Support/Helmp/history.json")
        );
        assert_eq!(event.server_name, None);
        assert_eq!(
            event.exception.values[0].value.as_deref(),
            Some("~/x: Permission denied")
        );
    }
}
