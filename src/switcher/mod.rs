//! App 切换条的宿主部分（清单格式、校验和纯逻辑见 `providers::plugins::switcher`）。
//!
//! - 主线程上一个循环：每 [`SYNC_EVERY`] 按已启用插件和偏好设置算一次生效设置，变了就重设监听的修饰键；
//!   收按键监听线程（`tap`）发来的事件喂给 `Hold` 状态机，到点弹出浮层（`overlay`），松开收起。
//! - 有插件要切换条、但 Helmp 没有辅助功能权限时：弹一次系统授权框（每次启动最多一次），
//!   之后每次同步都检查，授权后自动开始监听，不用重启。
//! - 埋点：每次切换（来源、按键还是点击，不发 App 名）；缺权限；监听创建失败、打开 App 失败上报 Sentry。

mod apps;
mod overlay;
mod tap;

use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures_lite::future::race;
use gpui_kit::*;

use crate::providers::plugins::registry;
use crate::providers::plugins::switcher::{self, AppEntry, Effect, Hold, Settings};
use tap::Event;

/// 多久重新算一次生效设置（插件启用 / 停用、改偏好设置后最晚这么久生效）。
const SYNC_EVERY: Duration = Duration::from_secs(2);

static EVENTS: OnceLock<async_channel::Sender<Event>> = OnceLock::new();
/// 图形自检读的状态：最近一次弹出时列了哪些 App、提示，以及选中了哪个。
static SNAPSHOT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn snapshot(line: String) {
    if let Ok(mut snap) = SNAPSHOT.lock() {
        *snap = line;
    }
}

/// 图形自检：切换条现在是否显示，以及最近一次的列表 / 选择。
pub fn self_test_state() -> String {
    let visible = tap::VISIBLE.load(std::sync::atomic::Ordering::Relaxed);
    let snap = SNAPSHOT.lock().map(|s| s.clone()).unwrap_or_default();
    format!("visible={visible} listening={} {snap}", tap::installed())
}

/// 图形自检：切换条是否正在显示。
pub fn visible() -> bool {
    tap::VISIBLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 全局快捷键（如 ⌥Space）被按下：还没弹出的切换条取消。Carbon 热键可能先于按键监听拿走这次按键。
pub fn interrupt() {
    if let Some(events) = EVENTS.get() {
        let _ = events.try_send(Event::Interrupt);
    }
}

#[derive(Default)]
struct Runtime {
    settings: Option<Settings>,
    hold: Hold,
    timer: Option<Instant>,
    window: Option<AnyWindowHandle>,
    apps: Vec<AppEntry>,
    /// 这次启动已经弹过辅助功能授权框。
    prompted: bool,
    /// 有权限却建不了监听：这次启动不再重试（已上报）。
    tap_failed: bool,
    /// 上次写过日志的问题（同样的问题不每两秒写一遍）。
    reported: Vec<String>,
}

/// 启动切换条（只在图形界面里调用一次）。
pub fn start(cx: &mut App) {
    let (events, receiver) = async_channel::unbounded();
    let _ = EVENTS.set(events.clone());
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut rt = Runtime::default();
        let mut next_sync = Instant::now();
        loop {
            let now = Instant::now();
            if now >= next_sync {
                cx.update(|_| sync(&mut rt, &events));
                next_sync = now + SYNC_EVERY;
            }
            let wake = rt.timer.map_or(next_sync, |at| at.min(next_sync));
            let timer = cx
                .background_executor()
                .timer(wake.saturating_duration_since(Instant::now()));
            let event = race(async { receiver.recv().await.ok() }, async {
                timer.await;
                None
            })
            .await;
            let Some(delay) = rt.settings.as_ref().map(|s| s.delay) else {
                continue;
            };
            let now = Instant::now();
            let effect = match event {
                None => match rt.timer {
                    Some(at) if now >= at => {
                        rt.timer = None;
                        rt.hold.tick(now, delay)
                    }
                    _ => Effect::None,
                },
                Some(Event::Flags { alone }) => rt.hold.flags(alone, now, delay),
                Some(Event::Interrupt) => rt.hold.interrupt(),
                Some(Event::Escape) => rt.hold.dismiss(),
                Some(Event::Select(ix) | Event::Click(ix)) => match rt.apps.get(ix).cloned() {
                    Some(app) => {
                        let source = rt.settings.as_ref().map_or("", |s| s.source.name());
                        let by = if matches!(event, Some(Event::Click(_))) {
                            "click"
                        } else {
                            "key"
                        };
                        crate::trace::log(format!("switcher: open #{ix}"));
                        snapshot(format!("picked={:?} by={by}", app.name));
                        crate::telemetry::app_switcher_open(source, by, rt.apps.len());
                        cx.background_executor()
                            .spawn(async move {
                                if let Err(err) = apps::open(&app) {
                                    eprintln!("helmp: 切换条打开 {} 失败：{err:#}", app.path);
                                    crate::telemetry::report("switcher.open", &err);
                                }
                            })
                            .detach();
                        rt.hold.dismiss()
                    }
                    // 这一格没有 App：吞掉按键，什么也不做。
                    None => Effect::None,
                },
            };
            cx.update(|cx| apply(&mut rt, effect, &events, cx));
        }
    })
    .detach();
}

fn apply(rt: &mut Runtime, effect: Effect, events: &async_channel::Sender<Event>, cx: &mut App) {
    match effect {
        Effect::None => {}
        Effect::Arm { at } => rt.timer = Some(at),
        Effect::Show => show(rt, events, cx),
        Effect::Hide => hide(rt, cx),
    }
}

fn show(rt: &mut Runtime, events: &async_channel::Sender<Event>, cx: &mut App) {
    let Some(settings) = &rt.settings else {
        return;
    };
    let mut missing = Vec::new();
    rt.apps = apps::list(settings, &mut missing);
    let note = if !missing.is_empty() {
        Some(crate::i18n::trf!(
            "找不到：{}（在设置 › 插件里改）",
            "Not found: {} (change it in Settings › Plugins)",
            missing.join(crate::i18n::tr("、", ", "))
        ))
    } else if rt.apps.is_empty() {
        Some(crate::i18n::tr("没有可切换的 App", "No apps to switch to").to_string())
    } else {
        None
    };
    let events = events.clone();
    let pick: Rc<dyn Fn(usize)> = Rc::new(move |ix| {
        let _ = events.try_send(Event::Click(ix));
    });
    match overlay::open(rt.apps.clone(), note, pick, cx) {
        Ok(handle) => {
            hide(rt, cx);
            rt.window = Some(handle);
            tap::VISIBLE.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::trace::log(format!("switcher: shown {} apps", rt.apps.len()));
            let names: Vec<&str> = rt.apps.iter().map(|app| app.name.as_str()).collect();
            snapshot(format!("apps={names:?} note={missing:?}"));
        }
        Err(err) => {
            eprintln!("helmp: 切换条打不开：{err:#}");
            crate::telemetry::report("switcher.overlay", &err);
        }
    }
}

fn hide(rt: &mut Runtime, cx: &mut App) {
    tap::VISIBLE.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some(handle) = rt.window.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        crate::trace::log("switcher: hidden");
    }
}

/// 按已启用插件和偏好设置更新生效设置，必要时装上按键监听。
fn sync(rt: &mut Runtime, events: &async_channel::Sender<Event>) {
    let config = crate::config::get();
    let entries = registry::current();
    let mut problems = Vec::new();
    let settings = switcher::active(&config, &entries).and_then(|(plugin, others)| {
        if !others.is_empty() {
            problems.push(crate::i18n::trf!(
                "几个插件都提供了 App 切换条，只用 {}（没生效的：{}）",
                "several plugins provide an app switcher; using {} (ignored: {})",
                plugin.id(),
                others.join(", ")
            ));
        }
        switcher::settings_of(&plugin, &mut problems)
    });
    if problems != rt.reported {
        for problem in &problems {
            eprintln!("helmp: 切换条：{problem}");
        }
        rt.reported = problems;
    }
    if settings != rt.settings {
        crate::trace::log(format!("switcher: settings {settings:?}"));
        tap::set_modifier(settings.as_ref().map(|s| s.modifier));
        rt.hold = Hold::default();
        rt.timer = None;
        rt.settings = settings;
    }
    if rt.settings.is_none() || tap::installed() || rt.tap_failed {
        return;
    }
    if crate::permissions::accessibility_trusted() {
        match tap::install(events.clone()) {
            Ok(()) => crate::trace::log("switcher: listening"),
            Err(err) => {
                eprintln!("helmp: 切换条监听按键失败：{err:#}");
                crate::telemetry::report("switcher.tap", &err);
                // 不每两秒重试刷屏：等下次启动。
                rt.tap_failed = true;
            }
        }
    } else if !rt.prompted {
        rt.prompted = true;
        eprintln!("helmp: App 切换条需要辅助功能权限，已请求授权");
        crate::telemetry::app_switcher_permission_missing();
        crate::permissions::prompt_accessibility();
    }
}
