//! App 切换条（清单的 `switcher`）：单独按住一个修饰键一会儿，屏幕中间弹出一排带编号的 App，
//! 按住不放再按编号（1…9、0、A…Z）切换到它或打开它，松开修饰键就收起。
//!
//! 这里只放和平台无关、可以单测的部分：清单校验、按偏好设置解析出生效的设置、修饰键判定、
//! 「按住多久才弹出」的状态机、各来源的 App 怎么排、编号怎么分配。监听按键、浮层窗口、
//! 读运行中的 App 和程序坞、打开 App 在 `crate::switcher`。
//!
//! - 同时只有一个切换条生效：几个已启用的插件都声明了 `switcher` 时，取插件 id 排序最前的那个。
//! - 修饰键必须是「单独」按住：同时按着别的修饰键（⌥⌘、⇧⌥……）不算；按住期间按了别的键、点了鼠标，
//!   或在弹出前就松开，都取消，所以 ⌥Space（唤起面板）、⌥← 这类组合和 ⌥ 拖拽不会带出切换条。
//! - 只在切换条显示期间拦截编号键；平时一个键也不吞。

use std::time::{Duration, Instant};

use super::exec;
use super::manifest::{Manifest, PrefKind, SwitcherSpec};
use super::registry::{Entry, Plugin, State};
use crate::config::Config;
use crate::i18n::{tr, trf};

/// 按住多久才弹出（毫秒）：默认值与上下限。
pub const DEFAULT_DELAY_MS: u64 = 300;
pub const MIN_DELAY_MS: u64 = 100;
pub const MAX_DELAY_MS: u64 = 1000;
/// 编号键的顺序；最多列这么多个 App。
pub const KEYS: [char; 36] = [
    '1', '2', '3', '4', '5', '6', '7', '8', '9', '0', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I',
    'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
];

// ---------------------------------------------------------------- 修饰键

/// 按住哪个修饰键。左右不分的写法（option、command）两边都算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Option,
    RightOption,
    Command,
    RightCommand,
    Control,
}

/// `CGEventFlags` 里与修饰键有关的位（与设备无关的位 + 区分左右的设备位）。
pub mod flags {
    pub const SHIFT: u64 = 1 << 17;
    pub const CONTROL: u64 = 1 << 18;
    pub const OPTION: u64 = 1 << 19;
    pub const COMMAND: u64 = 1 << 20;
    pub const LEFT_COMMAND: u64 = 0x08;
    pub const RIGHT_COMMAND: u64 = 0x10;
    pub const LEFT_OPTION: u64 = 0x20;
    pub const RIGHT_OPTION: u64 = 0x40;
}

impl Modifier {
    pub const ALL: [&'static str; 5] = [
        "option",
        "right-option",
        "command",
        "right-command",
        "control",
    ];

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "option" => Modifier::Option,
            "right-option" => Modifier::RightOption,
            "command" => Modifier::Command,
            "right-command" => Modifier::RightCommand,
            "control" => Modifier::Control,
            _ => return None,
        })
    }

    fn bit(self) -> u64 {
        match self {
            Modifier::Option | Modifier::RightOption => flags::OPTION,
            Modifier::Command | Modifier::RightCommand => flags::COMMAND,
            Modifier::Control => flags::CONTROL,
        }
    }

    /// 这组标志是不是「只按着这个修饰键」。Caps Lock、fn、数字小键盘这些位不管。
    pub fn held_alone(self, raw: u64) -> bool {
        let all = flags::SHIFT | flags::CONTROL | flags::OPTION | flags::COMMAND;
        if raw & all != self.bit() {
            return false;
        }
        match self {
            Modifier::RightOption => {
                raw & flags::RIGHT_OPTION != 0 && raw & flags::LEFT_OPTION == 0
            }
            Modifier::RightCommand => {
                raw & flags::RIGHT_COMMAND != 0 && raw & flags::LEFT_COMMAND == 0
            }
            _ => true,
        }
    }

    /// 编号键按下时标志里还带着这个修饰键（不要求单独：按编号时手指可能碰到 ⇧）。
    pub fn still_held(self, raw: u64) -> bool {
        raw & self.bit() != 0
    }
}

// ---------------------------------------------------------------- 来源

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 正在运行的 App（有程序坞图标的那些），按启动顺序。
    Running,
    /// 程序坞：访达、程序坞里固定的 App，再接上正在运行、但没固定在程序坞里的 App。
    Dock,
    /// 清单 / 偏好设置里列的 App，按列的顺序。
    Pinned,
}

impl Source {
    pub const ALL: [&'static str; 3] = ["running", "dock", "pinned"];

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Source::Running,
            "dock" => Source::Dock,
            "pinned" => Source::Pinned,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::Running => "running",
            Source::Dock => "dock",
            Source::Pinned => "pinned",
        }
    }
}

// ---------------------------------------------------------------- 清单校验

/// `{{pref.<id>}}`（整段，允许两侧空格）里的 id。
fn pref_ref(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix("{{")?.strip_suffix("}}")?.trim();
    inner.strip_prefix("pref.")
}

/// 校验 `switcher`。返回 (位置, 原因)。
pub fn check(spec: &SwitcherSpec, manifest: &Manifest) -> Vec<(String, String)> {
    let mut errors = Vec::new();
    let choice = |field: &str, value: &str, allowed: &[&str], errors: &mut Vec<(String, String)>| {
        let at = format!("switcher.{field}");
        let list = allowed.join(" / ");
        match pref_ref(value) {
            Some(id) => match manifest.preference(id) {
                None => errors.push((
                    at,
                    trf!("没有 id 为 {id:?} 的偏好设置", "there's no preference with id {id:?}"),
                )),
                Some(pref) if pref.kind != PrefKind::Select => errors.push((
                    at,
                    trf!(
                        "偏好设置 {id:?} 要是 select（选项只能是 {list}）",
                        "preference {id:?} must be a select (with options among {list})"
                    ),
                )),
                Some(pref) => {
                    for option in &pref.options {
                        if !allowed.contains(&option.value.as_str()) {
                            errors.push((
                                at.clone(),
                                trf!(
                                    "偏好设置 {id:?} 的选项 {:?} 不是 {list} 之一",
                                    "option {:?} of preference {id:?} isn't one of {list}",
                                    option.value
                                ),
                            ));
                        }
                    }
                }
            },
            None if !allowed.contains(&value) => errors.push((
                at,
                trf!(
                    "{value:?} 不是 {list} 之一，也不是 {{{{pref.<id>}}}}",
                    "{value:?} isn't one of {list} or {{{{pref.<id>}}}}"
                ),
            )),
            None => {}
        }
    };
    if let Some(modifier) = &spec.modifier {
        choice("modifier", modifier, &Modifier::ALL, &mut errors);
    }
    if let Some(source) = &spec.source {
        choice("source", source, &Source::ALL, &mut errors);
    }
    let apps_given = match spec.apps.as_deref() {
        None => false,
        Some(apps) => match pref_ref(apps) {
            Some(id) => match manifest.preference(id) {
                Some(pref) if pref.kind == PrefKind::Text => true,
                Some(_) => {
                    errors.push((
                        "switcher.apps".into(),
                        trf!("偏好设置 {id:?} 要是 text", "preference {id:?} must be text"),
                    ));
                    true
                }
                None => {
                    errors.push((
                        "switcher.apps".into(),
                        trf!("没有 id 为 {id:?} 的偏好设置", "there's no preference with id {id:?}"),
                    ));
                    true
                }
            },
            None if apps.contains("{{") => {
                errors.push((
                    "switcher.apps".into(),
                    tr(
                        "要么写 App 列表，要么整段是 {{pref.<id>}}",
                        "write the app list itself, or make the whole value {{pref.<id>}}",
                    )
                    .into(),
                ));
                true
            }
            None => !parse_apps(apps).is_empty(),
        },
    };
    let may_be_pinned = match spec.source.as_deref() {
        Some(source) => match pref_ref(source) {
            Some(id) => manifest
                .preference(id)
                .is_some_and(|pref| pref.options.iter().any(|o| o.value == "pinned")),
            None => source == "pinned",
        },
        None => false,
    };
    if may_be_pinned && !apps_given {
        errors.push((
            "switcher.apps".into(),
            tr(
                "source 可以是 pinned 时要写 apps（App 列表或 {{pref.<id>}}）",
                "apps is required when source can be pinned (an app list or {{pref.<id>}})",
            )
            .into(),
        ));
    }
    if let Some(delay) = spec.delay_ms
        && !(MIN_DELAY_MS..=MAX_DELAY_MS).contains(&delay)
    {
        errors.push((
            "switcher.delayMs".into(),
            trf!(
                "要在 {MIN_DELAY_MS} 到 {MAX_DELAY_MS} 之间",
                "must be between {MIN_DELAY_MS} and {MAX_DELAY_MS}"
            ),
        ));
    }
    errors
}

/// App 列表：按行或逗号拆开，去掉空白和空项。
pub fn parse_apps(text: &str) -> Vec<String> {
    text.split(['\n', ',', '，'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(String::from)
        .collect()
}

// ---------------------------------------------------------------- 生效的设置

/// 当前生效的切换条设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub plugin_id: String,
    pub modifier: Modifier,
    pub source: Source,
    pub apps: Vec<String>,
    pub delay: Duration,
}

impl Settings {
    /// 按偏好设置的当前值解析。值不认识时（用户手改了配置）退回默认并在 `problems` 里写明。
    pub fn resolve(
        plugin_id: &str,
        spec: &SwitcherSpec,
        pref: impl Fn(&str) -> String,
        problems: &mut Vec<String>,
    ) -> Self {
        let value = |raw: &Option<String>| -> Option<String> {
            let raw = raw.as_deref()?;
            Some(match pref_ref(raw) {
                Some(id) => pref(id),
                None => raw.to_string(),
            })
        };
        let modifier = match value(&spec.modifier) {
            None => Modifier::Option,
            Some(text) => Modifier::parse(text.trim()).unwrap_or_else(|| {
                problems.push(trf!(
                    "修饰键 {text:?} 不认识，改用 option",
                    "unknown modifier {text:?}; using option"
                ));
                Modifier::Option
            }),
        };
        let source = match value(&spec.source) {
            None => Source::Running,
            Some(text) => Source::parse(text.trim()).unwrap_or_else(|| {
                problems.push(trf!(
                    "来源 {text:?} 不认识，改用 running",
                    "unknown source {text:?}; using running"
                ));
                Source::Running
            }),
        };
        let apps = value(&spec.apps).map(|text| parse_apps(&text)).unwrap_or_default();
        let delay = spec
            .delay_ms
            .unwrap_or(DEFAULT_DELAY_MS)
            .clamp(MIN_DELAY_MS, MAX_DELAY_MS);
        Settings {
            plugin_id: plugin_id.to_string(),
            modifier,
            source,
            apps,
            delay: Duration::from_millis(delay),
        }
    }
}

/// 已启用插件里第一个声明了 `switcher` 的（按插件 id 排序）。
pub fn active(config: &Config, entries: &[Entry]) -> Option<(std::sync::Arc<Plugin>, Vec<String>)> {
    let mut candidates: Vec<&Entry> = entries
        .iter()
        .filter(|entry| entry.state(config) == State::Enabled)
        .filter(|entry| entry.plugin().is_some_and(|p| p.manifest.switcher.is_some()))
        .collect();
    candidates.sort_by(|a, b| a.id.cmp(&b.id));
    let first = candidates.first()?.plugin()?.clone();
    let others = candidates.iter().skip(1).map(|entry| entry.id.clone()).collect();
    Some((first, others))
}

/// 按插件当前的偏好设置算出生效设置。
pub fn settings_of(plugin: &Plugin, problems: &mut Vec<String>) -> Option<Settings> {
    let spec = plugin.manifest.switcher.as_ref()?;
    Some(Settings::resolve(
        plugin.id(),
        spec,
        |id| exec::plain_pref_value(plugin, id),
        problems,
    ))
}

// ---------------------------------------------------------------- 按住多久才弹出

/// 按住修饰键的状态机。由按键监听线程喂事件，返回要做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hold {
    #[default]
    Idle,
    /// 单独按住了修饰键，`since` 起算，到时候还按着就弹出。
    Pending { since: Instant },
    Shown,
    /// 被打断（按了别的键）或刚选完：等松开修饰键，回到 Idle 才会重新计时。
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    /// 到 `at` 时调用 [`Hold::tick`]。
    Arm { at: Instant },
    Show,
    Hide,
}

impl Hold {
    /// 修饰键状态变了：`alone` 表示现在只按着那个修饰键。
    pub fn flags(&mut self, alone: bool, now: Instant, delay: Duration) -> Effect {
        match (*self, alone) {
            (Hold::Idle, true) => {
                *self = Hold::Pending { since: now };
                Effect::Arm { at: now + delay }
            }
            (Hold::Pending { .. }, false) => {
                *self = Hold::Idle;
                Effect::None
            }
            (Hold::Shown, false) => {
                *self = Hold::Idle;
                Effect::Hide
            }
            (Hold::Interrupted, false) => {
                *self = Hold::Idle;
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// 按了别的键、点了鼠标、或唤起了面板：还没弹出就取消（之后要重新按下修饰键才会再计时）。
    /// 已经弹出时不管（编号键由监听线程处理）。
    pub fn interrupt(&mut self) -> Effect {
        if matches!(self, Hold::Pending { .. }) {
            *self = Hold::Interrupted;
        }
        Effect::None
    }

    /// 定时器到点。
    pub fn tick(&mut self, now: Instant, delay: Duration) -> Effect {
        match *self {
            Hold::Pending { since } if now.duration_since(since) >= delay => {
                *self = Hold::Shown;
                Effect::Show
            }
            Hold::Pending { since } => Effect::Arm { at: since + delay },
            _ => Effect::None,
        }
    }

    /// 选了一个 App，或按了 Esc：收起，直到松开修饰键再按下才会再弹出。
    pub fn dismiss(&mut self) -> Effect {
        if *self == Hold::Shown {
            *self = Hold::Interrupted;
            return Effect::Hide;
        }
        Effect::None
    }
}

// ---------------------------------------------------------------- App 列表

/// 切换条上的一个 App。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    /// .app 路径（打开、取图标用）。
    pub path: String,
    pub running: bool,
}

/// 按来源排出要显示的 App，最多 [`KEYS`] 个。`running` 是正在运行的普通 App（启动顺序），
/// `dock` 是程序坞里固定的 App，`pinned` 是解析好的固定列表。同一个路径只出现一次。
pub fn order(
    source: Source,
    running: &[AppEntry],
    dock: &[AppEntry],
    pinned: &[AppEntry],
) -> Vec<AppEntry> {
    let is_running = |path: &str| running.iter().any(|app| app.path == path);
    let mut out: Vec<AppEntry> = Vec::new();
    let push = |app: &AppEntry, out: &mut Vec<AppEntry>| {
        if !out.iter().any(|seen| seen.path == app.path) {
            out.push(AppEntry {
                running: is_running(&app.path),
                ..app.clone()
            });
        }
    };
    match source {
        Source::Running => running.iter().for_each(|app| push(app, &mut out)),
        Source::Dock => {
            dock.iter().for_each(|app| push(app, &mut out));
            running.iter().for_each(|app| push(app, &mut out));
        }
        Source::Pinned => pinned.iter().for_each(|app| push(app, &mut out)),
    }
    out.truncate(KEYS.len());
    out
}

#[cfg(test)]
mod tests {
    // gpui_kit::* 里也有一个 `test` 属性宏，经 `super::*` 引入后会遮住标准库的。
    use core::prelude::v1::test;

    use super::*;
    use crate::providers::plugins::manifest;

    fn manifest(switcher: &str, prefs: &str) -> Result<Manifest, Vec<String>> {
        let text = format!(
            r#"{{"schemaVersion":1,"id":"com.example.switcher","name":"S","version":"1.0.0","author":"a",
               "preferences":[{prefs}],"switcher":{switcher}}}"#
        );
        crate::i18n::with_lang(crate::i18n::Lang::En, || manifest::parse(&text, None))
    }

    fn errors(switcher: &str, prefs: &str) -> String {
        manifest(switcher, prefs).err().unwrap_or_default().join("\n")
    }

    const MODE: &str = r#"{"id":"mode","type":"select","title":"Mode","default":"running",
        "options":[{"title":"Running","value":"running"},{"title":"Pinned","value":"pinned"}]}"#;
    const APPS: &str = r#"{"id":"apps","type":"text","title":"Apps"}"#;

    #[test]
    fn switcher_alone_is_a_valid_plugin() {
        // 只提供切换条、没有命令的插件也是完整的插件（和只带主题的插件一样）。
        assert!(manifest("{}", "").is_ok());
        let full = manifest(
            r#"{"modifier":"right-command","source":"{{pref.mode}}","apps":"{{pref.apps}}","delayMs":250}"#,
            &format!("{MODE},{APPS}"),
        );
        assert!(full.is_ok(), "{full:?}");
    }

    #[test]
    fn rejects_values_helmp_wouldnt_understand() {
        // 拼错的修饰键 / 来源要在启用前报出来，不能等到用户按住 ⌥ 没反应才发现。
        assert!(errors(r#"{"modifier":"alt"}"#, "").contains("switcher.modifier"));
        assert!(errors(r#"{"source":"recent"}"#, "").contains("switcher.source"));
        assert!(errors(r#"{"delayMs":5000}"#, "").contains("switcher.delayMs"));
        // 偏好设置的选项里混进了 Helmp 不认识的值，同样报。
        let bad_option = r#"{"id":"mode","type":"select","title":"M",
            "options":[{"title":"A","value":"running"},{"title":"B","value":"recent"}]}"#;
        assert!(errors(r#"{"source":"{{pref.mode}}"}"#, bad_option).contains("\"recent\""));
        // 引用的偏好设置不存在 / 类型不对。
        assert!(errors(r#"{"source":"{{pref.nope}}"}"#, "").contains("nope"));
        assert!(errors(r#"{"modifier":"{{pref.apps}}"}"#, APPS).contains("must be a select"));
        assert!(errors(r#"{"apps":"Safari {{pref.x}}"}"#, "").contains("switcher.apps"));
    }

    #[test]
    fn pinned_needs_an_app_list() {
        // 固定模式没有 App 可列时，切换条弹出来是空的：清单里就要报。
        assert!(errors(r#"{"source":"pinned"}"#, "").contains("apps is required"));
        assert!(errors(r#"{"source":"{{pref.mode}}"}"#, MODE).contains("apps is required"));
        assert!(manifest(r#"{"source":"pinned","apps":"Safari, 微信"}"#, "").is_ok());
        assert!(manifest(r#"{"source":"{{pref.mode}}","apps":"{{pref.apps}}"}"#, &format!("{MODE},{APPS}")).is_ok());
    }

    #[test]
    fn settings_follow_preferences_and_fall_back_loudly() {
        let spec = manifest(
            r#"{"modifier":"command","source":"{{pref.mode}}","apps":"{{pref.apps}}"}"#,
            &format!("{MODE},{APPS}"),
        )
        .unwrap()
        .switcher
        .unwrap();
        let mut problems = vec![];
        let settings = Settings::resolve(
            "p",
            &spec,
            |id| match id {
                "mode" => "pinned".into(),
                "apps" => "Safari\n微信，  Notes ,".into(),
                _ => String::new(),
            },
            &mut problems,
        );
        assert_eq!(settings.modifier, Modifier::Command);
        assert_eq!(settings.source, Source::Pinned);
        assert_eq!(settings.apps, ["Safari", "微信", "Notes"]);
        assert_eq!(settings.delay, Duration::from_millis(DEFAULT_DELAY_MS));
        assert!(problems.is_empty());

        // 配置被手改成不认识的值：照常能用（退回默认），但要说出来。
        let settings = Settings::resolve("p", &spec, |_| "weird".into(), &mut problems);
        assert_eq!(settings.source, Source::Running);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn only_the_modifier_alone_counts() {
        use flags::*;
        // ⌥ 单独按住才算；⌥⌘、⇧⌥ 是别的快捷键的开头，不能带出切换条。
        assert!(Modifier::Option.held_alone(OPTION | LEFT_OPTION));
        assert!(Modifier::Option.held_alone(OPTION | RIGHT_OPTION));
        assert!(!Modifier::Option.held_alone(OPTION | COMMAND | LEFT_OPTION | LEFT_COMMAND));
        assert!(!Modifier::Option.held_alone(OPTION | SHIFT));
        assert!(!Modifier::Option.held_alone(0));
        // Caps Lock（1<<16）亮着不影响。
        assert!(Modifier::Option.held_alone(OPTION | LEFT_OPTION | (1 << 16)));
        // 区分左右：右 ⌘ 模式下，按左 ⌘（日常 ⌘C 的那只手）不弹出。
        assert!(Modifier::RightCommand.held_alone(COMMAND | RIGHT_COMMAND));
        assert!(!Modifier::RightCommand.held_alone(COMMAND | LEFT_COMMAND));
        assert!(!Modifier::RightCommand.held_alone(COMMAND | LEFT_COMMAND | RIGHT_COMMAND));
        assert!(Modifier::Control.held_alone(CONTROL | 0x01));
        assert!(Modifier::Option.still_held(OPTION | SHIFT));
    }

    #[test]
    fn quick_chords_never_show_the_bar() {
        let delay = Duration::from_millis(300);
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);

        // 按住不动：到点弹出，松开收起。
        let mut hold = Hold::default();
        assert_eq!(hold.flags(true, t0, delay), Effect::Arm { at: at(300) });
        assert_eq!(hold.tick(at(150), delay), Effect::Arm { at: at(300) });
        assert_eq!(hold.tick(at(300), delay), Effect::Show);
        assert_eq!(hold.flags(false, at(900), delay), Effect::Hide);
        assert_eq!(hold, Hold::Idle);

        // ⌥Space：空格在弹出前按下，取消；之后一直按着 ⌥ 也不再弹出。
        let mut hold = Hold::default();
        hold.flags(true, t0, delay);
        hold.interrupt();
        assert_eq!(hold.tick(at(400), delay), Effect::None);
        assert_eq!(hold.flags(true, at(500), delay), Effect::None);
        // 松开再按下，重新计时。
        assert_eq!(hold.flags(false, at(600), delay), Effect::None);
        assert_eq!(hold.flags(true, at(700), delay), Effect::Arm { at: at(1000) });

        // 弹出前就松开：什么都不发生。
        let mut hold = Hold::default();
        hold.flags(true, t0, delay);
        hold.flags(false, at(100), delay);
        assert_eq!(hold.tick(at(300), delay), Effect::None);

        // 选完一个 App 收起；继续按着 ⌥ 不会马上又弹出来。
        let mut hold = Hold::default();
        hold.flags(true, t0, delay);
        hold.tick(at(300), delay);
        assert_eq!(hold.dismiss(), Effect::Hide);
        assert_eq!(hold.tick(at(900), delay), Effect::None);
        assert_eq!(hold.flags(false, at(950), delay), Effect::None);
        assert_eq!(hold, Hold::Idle);
    }

    fn app(name: &str) -> AppEntry {
        AppEntry {
            name: name.into(),
            path: format!("/Applications/{name}.app"),
            running: false,
        }
    }

    #[test]
    fn dock_order_keeps_pinned_first_then_running() {
        // 编号要稳定好记：程序坞固定的 App 在前、按程序坞顺序，没固定的运行中 App 接在后面，不重复。
        let running = [app("Notes"), app("Safari")];
        let dock = [app("Finder"), app("Safari"), app("Mail")];
        let names = |list: Vec<AppEntry>| list.into_iter().map(|a| (a.name, a.running)).collect::<Vec<_>>();
        assert_eq!(
            names(order(Source::Dock, &running, &dock, &[])),
            [
                ("Finder".into(), false),
                ("Safari".into(), true),
                ("Mail".into(), false),
                ("Notes".into(), true)
            ]
        );
        assert_eq!(
            names(order(Source::Running, &running, &dock, &[])),
            [("Notes".into(), true), ("Safari".into(), true)]
        );
        assert_eq!(
            names(order(Source::Pinned, &running, &dock, &[app("Mail"), app("Notes")])),
            [("Mail".into(), false), ("Notes".into(), true)]
        );
        let many: Vec<AppEntry> = (0..50).map(|i| app(&format!("A{i}"))).collect();
        assert_eq!(order(Source::Running, &many, &[], &[]).len(), KEYS.len());
    }
}
