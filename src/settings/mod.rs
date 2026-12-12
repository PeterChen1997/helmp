//! 设置窗口（设计稿 09–12：通用、扩展、模型、Agent、剪贴板、截图、外观、关于）。
//!
//! 标准窗口 840 × 640，透明标题栏保留红绿灯；左侧毛玻璃侧栏（搜索 + 8 个页面），右侧分组表单。
//! 每个控件直接读写 `crate::config`：渲染时读当前快照，改动立即 `config::update` 落盘；
//! 写盘失败时在页面底部显示原因，配置保持原值。

mod hotkey;
mod model;
mod pages;
mod mcp_pane;
mod plugins_pane;
pub(crate) mod system;
mod widgets;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::config::{self, Config};
use crate::hotkey::Command;
use crate::i18n::{tr, trf};
use crate::style::{self, Palette};

use hotkey::{HotkeyEvent, HotkeyRecorder};
pub use model::{Page, extension_meta};
pub use plugins_pane::reveal as reveal_plugin;

const WINDOW_SIZE: Size<Pixels> = size(px(840.), px(640.));
const SIDEBAR_WIDTH: Pixels = px(220.);

/// 唯一的设置窗口。
struct SettingsWindow(AnyWindowHandle);

impl Global for SettingsWindow {}

/// 打开设置并切到指定页（深链接 `helmp://settings/<页面>`）。
pub fn open_page(cx: &mut App, page: Page) {
    open(cx);
    let Some(handle) = cx.try_global::<SettingsWindow>().map(|global| global.0) else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        let view = window
            .root::<base::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<SettingsView>().ok());
        if let Some(view) = view {
            view.update(cx, |view, cx| view.select_page(page, cx));
        }
    });
}

/// `helmp://install-plugin?id=…`：打开设置 › 插件，从插件中心安装并定位到这个插件（显示权限确认卡片）。
pub fn install_plugin(cx: &mut App, id: &str) {
    open_page(cx, Page::Plugins);
    let Some(handle) = cx.try_global::<SettingsWindow>().map(|global| global.0) else {
        return;
    };
    let id = id.to_string();
    let _ = handle.update(cx, |_, window, cx| {
        let pane = window
            .root::<base::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<SettingsView>().ok())
            .and_then(|view| view.read(cx).plugins.clone().downcast::<plugins_pane::PluginsPane>().ok());
        if let Some(pane) = pane {
            pane.update(cx, |pane, cx| pane.install_from_center(id, None, cx));
        }
    });
}

/// `helmp://add-plugin-source?url=…&name=…`：打开设置 › 插件，把地址和名字预填进「添加插件源」表单。
/// 只预填，用户点「添加」才会真的加上；令牌也要用户自己填。
pub fn add_plugin_source(cx: &mut App, url: &str, name: &str) {
    open_page(cx, Page::Plugins);
    let Some(handle) = cx.try_global::<SettingsWindow>().map(|global| global.0) else {
        return;
    };
    let (url, name) = (url.to_string(), name.to_string());
    let _ = handle.update(cx, |_, window, cx| {
        let pane = window
            .root::<base::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<SettingsView>().ok())
            .and_then(|view| view.read(cx).plugins.clone().downcast::<plugins_pane::PluginsPane>().ok());
        if let Some(pane) = pane {
            pane.update(cx, |pane, cx| pane.open_source_form(&url, &name, window, cx));
        }
    });
}

/// 打开（或前置）设置窗口。菜单栏「设置…」与面板里的 ⌘, 调用它。
pub fn open(cx: &mut App) {
    let offscreen = self_test_offscreen();
    // App 是 Accessory 策略：不激活整个 App，窗口只会出现在别的 App 后面。
    if !offscreen {
        cx.activate(true);
    }
    if let Some(handle) = cx.try_global::<SettingsWindow>().map(|global| global.0)
        && handle
            .update(cx, |_, window, cx| {
                sync_component_theme(window, cx);
                if !offscreen {
                    window.activate_window();
                }
            })
            .is_ok()
    {
        return;
    }

    let bounds = if offscreen {
        Bounds::new(point(px(-10000.), px(-10000.)), WINDOW_SIZE)
    } else {
        Bounds::centered(None, WINDOW_SIZE, cx)
    };
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(window_title().into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(20.))),
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(720.), px(520.))),
        focus: !offscreen,
        // 自检时先不显示，挪到屏幕外再前置（见下），免得在屏幕上闪一下。
        show: !offscreen,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        // 毛玻璃由系统提供；内容区画 94% 的底色，侧栏画 70%，侧栏就透出模糊的桌面。
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    match open_transparent_window(options, cx, |window, cx| {
        cx.new(|cx| SettingsView::new(window, cx))
    }) {
        Ok(handle) => {
            cx.set_global(SettingsWindow(handle));
            let _ = handle.update(cx, |_, window, cx| {
                sync_component_theme(window, cx);
                if !offscreen {
                    window.activate_window();
                } else if let Some(ns_window) = crate::panel::ns_window(window) {
                    ns_window.setFrameOrigin(objc2_foundation::NSPoint::new(-10000.0, -10000.0));
                    ns_window.orderFrontRegardless();
                }
            });
        }
        Err(err) => eprintln!("helmp: 打开设置窗口失败：{err:#}"),
    }
}

/// 图形自检（`HELMP_SELF_TEST`）期间设置窗口摆在屏幕外：不激活 App、不成为 key window、
/// 不切出 Dock 图标，免得打扰正在用电脑的人（截图靠离屏渲染，见 `panel::snapshot`）。
pub(crate) fn self_test_offscreen() -> bool {
    std::env::var_os("HELMP_SELF_TEST").is_some()
}

/// 已打开的设置窗口（图形自检截图用）。
pub fn window_handle(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<SettingsWindow>().map(|global| global.0)
}

fn window_title() -> &'static str {
    tr("Helmp 设置", "Helmp Settings")
}

fn search_placeholder() -> &'static str {
    tr("搜索", "Search")
}

/// 同 `gpui_kit::open_window`，但 Root 底色透明：Root 默认铺主题底色（不透明），会盖住毛玻璃。
pub(crate) fn open_transparent_window<V: Render>(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> anyhow::Result<AnyWindowHandle> {
    let window = cx.open_window(options, |window, cx| {
        let view = build(window, cx);
        cx.new(|cx| base::Root::new(view, window, cx).bg(transparent_black()))
    })?;
    Ok(window.into())
}

/// 让 GPUI Component 的按钮、菜单、对话框跟随 `style::palette` 的明暗。
/// 组件主题是全局的：只在模式真的不同时切换，避免反复刷新所有窗口。
pub(crate) fn sync_component_theme(window: &mut Window, cx: &mut App) {
    let mode = if style::palette(window).dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    if cx.theme().mode != mode {
        Theme::change(mode, Some(window), cx);
    }
    // 组件主题的开关圆钮取窗口底色：深色下是近黑的圆钮压在深灰轨道上，关着的开关几乎看不见。
    // 照 macOS 原生开关一律用白色圆钮（切换明暗会重置主题色，所以每次都检查）。
    if cx.theme().switch_thumb != white() {
        Theme::update(cx, |theme| theme.colors.switch_thumb = white());
    }
}

/// 品牌图标（1024 px 原图缩放，Retina 下也清晰）。关于页与引导窗口共用。
pub(crate) fn brand_icon(size: Pixels) -> Img {
    static BYTES: &[u8] = include_bytes!("../../resources/AppIcon-1024.png");
    img(std::sync::Arc::new(Image::from_bytes(
        ImageFormat::Png,
        BYTES.to_vec(),
    )))
    .flex_none()
    .size(size)
}

/// 扩展表格里的一行。
struct ExtensionRow {
    id: &'static str,
    /// 插件声明的范围前缀（去掉空格），别名为空时作为占位提示。
    default_alias: Option<String>,
    alias: Entity<InputState>,
    /// 这个扩展的全局快捷键录制框（`hotkey::EXTENSION_SHORTCUTS` 里 provider 是它的每一条，按表顺序）。
    /// 没有快捷键命令的扩展为空，录了也不会生效，显示「—」。截图有「截图」「截图识别文字」两条，
    /// 各占一行、各自录制和查冲突。
    shortcuts: Vec<ShortcutRow>,
}

/// 扩展的一条快捷键：名称（截图一类有多条快捷键的扩展逐条显示）和录制框。
struct ShortcutRow {
    /// 配置里的快捷键位（`config.extensions[slot].hotkey`）。
    slot: &'static str,
    label: (&'static str, &'static str),
    recorder: Entity<HotkeyRecorder>,
}

pub struct SettingsView {
    page: Page,
    search: Entity<InputState>,
    search_query: String,
    hotkey: Entity<HotkeyRecorder>,
    /// 截图页的快捷键：「截图」「截图识别文字」两条并排（扩展表格的截图一行下面也各有一条，值都读配置，保持一致）。
    screenshot_hotkeys: Vec<ShortcutRow>,
    extensions: Vec<ExtensionRow>,
    models: AnyView,
    snippets: AnyView,
    /// 「插件」页（清单插件的管理），整页由 `plugins_pane` 提供。
    plugins: AnyView,
    /// 「MCP」页（MCP 服务器管理），整页由 `mcp_pane` 提供。
    mcp: AnyView,
    /// 扩展页脚本目录列表里选中的一项（用于「−」）。
    selected_script_dir: Option<String>,
    /// 剪贴板页忽略列表里选中的 bundle id。
    selected_ignored_app: Option<String>,
    /// 最近一次保存失败的原因。
    error: Option<String>,
    /// 「开机时自动启动」注册失败的原因（例如未打包运行）。
    login_error: Option<String>,
    /// 登录项的系统状态；未打包运行时为 None（查不到）。
    login_status: Option<system::LoginItemStatus>,
    /// bundle id → 已安装 App 的路径（忽略列表显示名字和图标用），按需查询后缓存。
    app_paths: std::collections::HashMap<String, Option<std::path::PathBuf>>,
    /// 已安排一次稍后重绘，等后台生成的 App 图标。
    icon_refresh_pending: bool,
    scroll: ScrollHandle,
    /// 上次取界面文案时的 `i18n::generation()`；不同说明语言切换了，要刷新建窗口时写死的文案。
    lang_generation: u64,
    /// 扩展页「网页搜索」的自定义引擎表单：名称、网址模板。
    web_engine_name: Entity<InputState>,
    web_engine_url: Entity<InputState>,
    /// 正在编辑的自定义引擎 id；None = 表单用于添加。
    web_engine_editing: Option<String>,
    /// 表单填写有误的原因（显示时按语言取文案）。
    web_engine_error: Option<model::EngineError>,
    /// 扩展页「文件搜索」：搜索范围、排除目录（逗号分隔），失焦或回车保存。
    files_roots: Entity<InputState>,
    files_excluded: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

/// 自定义引擎名称框的占位（随语言变，语言切换时刷新）。
fn web_engine_name_placeholder() -> &'static str {
    tr("名称，如 知乎", "Name, e.g. DuckDuckGo")
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if !self_test_offscreen() {
            crate::dock::track_window(cx);
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder()));
        let hotkey = cx.new(|cx| {
            HotkeyRecorder::new(
                Command::Toggle,
                || crate::hotkey::assigned_spec(&config::get(), Command::Toggle),
                false,
                false,
                window,
                cx,
            )
        });

        let mut subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |this, search, event: &InputEvent, _, cx| {
                    if let InputEvent::Change = event {
                        this.search_query = search.read(cx).value().to_string();
                        if !this.page.matches(&this.search_query)
                            && let Some(first) = Page::ALL
                                .into_iter()
                                .find(|page| page.matches(&this.search_query))
                        {
                            this.page = first;
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&hotkey, |this, _, event: &HotkeyEvent, cx| match event {
                HotkeyEvent::Changed(Some(hotkey)) => {
                    let hotkey = hotkey.clone();
                    this.save(cx, move |config| config.general.hotkey = hotkey);
                }
                // 唤起快捷键不能清空，录制框也不提供清除。
                HotkeyEvent::Changed(None) => {}
                HotkeyEvent::Reset => this.save(cx, |config| {
                    config.general.hotkey = crate::hotkey::DEFAULT_TOGGLE.into()
                }),
            }),
            // 录制框下方的提示由页面渲染：录制框状态一变就重绘页面。
            cx.observe(&hotkey, |_, _, cx| cx.notify()),
            // 跟随系统外观时，系统切换明暗要同步组件主题。
            cx.observe_window_appearance(window, |_, window, cx| {
                sync_component_theme(window, cx);
            }),
        ];

        let extensions = Self::extension_rows(window, cx, &mut subscriptions);
        let screenshot_hotkeys = Self::shortcut_rows("screenshot", window, cx, &mut subscriptions);
        let web_engine_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(web_engine_name_placeholder()));
        let web_engine_url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://example.com/search?q={query}")
        });
        let models = crate::models::settings_pane(window, cx);
        let snippets = pages::snippets_pane(window, cx);
        let plugins = plugins_pane::new(window, cx);
        let mcp = mcp_pane::new(window, cx);
        Self::watch_hotkey_registry(cx);
        let files = config::get().files.clone();
        let files_roots = Self::list_input(
            files.roots,
            "~",
            |config, list| config.files.roots = list,
            window,
            cx,
            &mut subscriptions,
        );
        let files_excluded = Self::list_input(
            files.excluded,
            "node_modules, target",
            |config, list| config.files.excluded = list,
            window,
            cx,
            &mut subscriptions,
        );

        // 自检 / 截图用：HELMP_SETTINGS_PAGE=<页面名> 直接打开某一页（中文或英文页名都行）。
        let page = std::env::var("HELMP_SETTINGS_PAGE")
            .ok()
            .and_then(|name| Page::from_name(&name))
            .unwrap_or(Page::General);

        Self {
            page,
            search,
            search_query: String::new(),
            hotkey,
            screenshot_hotkeys,
            extensions,
            models,
            snippets,
            plugins,
            mcp,
            selected_script_dir: None,
            selected_ignored_app: None,
            error: None,
            login_error: None,
            login_status: system::running_from_bundle().then(system::login_item_status),
            app_paths: Default::default(),
            icon_refresh_pending: false,
            scroll: ScrollHandle::new(),
            lang_generation: crate::i18n::generation(),
            web_engine_name,
            web_engine_url,
            web_engine_editing: None,
            web_engine_error: None,
            files_roots,
            files_excluded,
            _subscriptions: subscriptions,
        }
    }

    /// 逗号分隔的列表输入框（文件搜索的范围、排除目录）：失焦或回车时解析并保存。
    fn list_input(
        current: Vec<String>,
        placeholder: &'static str,
        apply: fn(&mut Config, Vec<String>),
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_value(model::format_list(&current), window, cx);
            state
        });
        subscriptions.push(cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let list = model::parse_list(&input.read(cx).value());
                    this.save(cx, move |config| apply(config, list));
                }
            },
        ));
        input
    }

    /// 插件列表来自启动器的引擎；启动器还没创建（理论上不会）时表格为空并打印原因。
    fn extension_rows(
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Vec<ExtensionRow> {
        let Some(global) = cx.try_global::<crate::engine::EngineGlobal>() else {
            eprintln!("helmp: 设置窗口找不到搜索引擎，扩展列表为空");
            return Vec::new();
        };
        let engine = global.0.clone();
        let scopes = engine.scopes();
        let mut rows = Vec::new();
        for id in engine.provider_ids() {
            let default_alias = scopes
                .iter()
                .find(|scope| scope.id == id)
                .and_then(|scope| model::default_alias(&scope.prefixes));
            let current = config::get()
                .extensions
                .get(id)
                .and_then(|ext| ext.alias.clone())
                .unwrap_or_default();
            let placeholder = default_alias.clone().unwrap_or_else(|| "—".into());
            let alias = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(current, window, cx);
                state
            });
            subscriptions.push(cx.subscribe_in(
                &alias,
                window,
                move |this, alias, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let value = model::normalize_alias(&alias.read(cx).value());
                        let unchanged = config::get()
                            .extensions
                            .get(id)
                            .and_then(|e| e.alias.clone())
                            == value;
                        if !unchanged {
                            this.save(cx, move |config| {
                                model::set_extension_alias(config, id, value)
                            });
                        }
                    }
                },
            ));
            let shortcuts = Self::shortcut_rows(id, window, cx, subscriptions);
            rows.push(ExtensionRow {
                id,
                default_alias,
                alias,
                shortcuts,
            });
        }
        rows
    }

    /// 插件 `provider` 的每条快捷键各一个录制框（见 [`ShortcutRow`]）。
    fn shortcut_rows(
        provider: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Vec<ShortcutRow> {
        crate::hotkey::shortcuts_of(provider)
            .filter_map(|shortcut| {
                let recorder = Self::shortcut_recorder(shortcut.slot, window, cx, subscriptions)?;
                Some(ShortcutRow {
                    slot: shortcut.slot,
                    label: (shortcut.label, shortcut.label_en),
                    recorder,
                })
            })
            .collect()
    }

    /// 某个快捷键位（`hotkey::EXTENSION_SHORTCUTS` 的 slot，一般就是插件 id）的录制框，改动写回
    /// `config.extensions[slot].hotkey`。这个键位没有快捷键命令时为 None。
    fn shortcut_recorder(
        slot: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Option<Entity<HotkeyRecorder>> {
        let command = crate::hotkey::extension_command(slot)?;
        let recorder = cx.new(|cx| {
            HotkeyRecorder::new(
                command,
                move || crate::hotkey::assigned_spec(&config::get(), command),
                true,
                true,
                window,
                cx,
            )
        });
        subscriptions.push(cx.subscribe(
            &recorder,
            move |this, _, event: &HotkeyEvent, cx| match event {
                HotkeyEvent::Changed(Some(hotkey)) => {
                    let hotkey = hotkey.clone();
                    this.save(cx, move |config| {
                        model::set_extension_hotkey(config, slot, Some(hotkey))
                    });
                }
                HotkeyEvent::Changed(None) => {
                    this.save(cx, |config| model::clear_extension_hotkey(config, slot))
                }
                HotkeyEvent::Reset => {
                    this.save(cx, |config| model::reset_extension_hotkey(config, slot))
                }
            },
        ));
        subscriptions.push(cx.observe(&recorder, |_, _, cx| cx.notify()));
        Some(recorder)
    }

    /// 全局快捷键在后台重新注册（改配置后 ≤50ms、或别的 App 抢占后），结果不经过本窗口：
    /// 轮询注册表的代数，变了就重绘，各行的「未生效」警示才跟得上。更新状态同理。窗口关闭后自行结束。
    fn watch_hotkey_registry(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let mut seen = (
                crate::hotkey::generation(),
                crate::updates::generation(),
                crate::providers::plugins::autoupdate::generation(),
                crate::providers::plugins::schedule::generation(),
            );
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let Some(this) = this.upgrade() else {
                    break;
                };
                // 更新状态（检查结果、下载进度）、插件自动更新和定时任务的结果也在后台线程变化，一并轮询。
                let now = (
                    crate::hotkey::generation(),
                    crate::updates::generation(),
                    crate::providers::plugins::autoupdate::generation(),
                    crate::providers::plugins::schedule::generation(),
                );
                if now != seen {
                    seen = now;
                    this.update(cx, |_, cx| cx.notify());
                }
            }
        })
        .detach();
    }

    /// 修改配置并落盘；失败时记下原因显示在页面底部（不吞掉）。
    fn save(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Config)) {
        match config::update(f) {
            Ok(()) => self.error = None,
            Err(err) => {
                eprintln!("helmp: 保存设置失败：{err:#}");
                crate::telemetry::report("settings.save", &err);
                self.error = Some(trf!(
                    "保存设置失败：{err:#}",
                    "Couldn't save settings: {err:#}"
                ));
            }
        }
        cx.notify();
    }

    /// 弹出菜单项用的回调：在菜单的 `App` 上下文里回到本视图保存。
    fn setter(
        &self,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Config) + 'static,
    ) -> widgets::MenuHandler {
        let this = cx.entity().downgrade();
        let f = std::rc::Rc::new(f);
        std::rc::Rc::new(move |_, cx| {
            let f = f.clone();
            if let Err(err) = this.update(cx, |this, cx| this.save(cx, |config| f(config))) {
                eprintln!("helmp: 设置窗口已关闭，未保存：{err:#}");
            }
        })
    }

    /// 语言切换后刷新建窗口时就固定下来的文案：窗口标题、搜索框占位。
    /// 其余文案每次渲染现取，随 `cx.notify` 重绘自然更新。
    /// 扩展行别名框的占位是插件默认前缀（或「—」），与语言无关，不用刷新。
    fn refresh_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(window_title());
        self.search.update(cx, |search, cx| {
            search.set_placeholder(search_placeholder(), window, cx)
        });
        self.web_engine_name.update(cx, |input, cx| {
            input.set_placeholder(web_engine_name_placeholder(), window, cx)
        });
        cx.notify();
    }

    fn select_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    fn render_sidebar(&self, pal: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().flex().flex_col().gap(px(1.));
        for page in Page::ALL {
            if !page.matches(&self.search_query) {
                continue;
            }
            let on = page == self.page;
            let (icon, tint) = page.icon();
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("nav-{page:?}")))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(on, |el| el.bg(pal.selection).text_color(pal.selection_fg))
                    .when(!on, |el| {
                        el.text_color(pal.fg).hover(|el| el.bg(pal.key_bg))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_page(page, cx);
                    }))
                    .child(widgets::tinted_icon(icon, tint, px(20.)))
                    .child(page.title()),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(SIDEBAR_WIDTH)
            .m(px(8.))
            .mr(px(0.))
            .px(px(8.))
            // 顶部留出红绿灯的位置（标题栏透明，红绿灯画在侧栏里）。
            .pt(px(40.))
            .pb(px(10.))
            .rounded(px(14.))
            .bg(pal.sidebar)
            .border_1()
            .border_color(pal.separator)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .mx(px(2.))
                    .mb(px(10.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .bg(pal.key_bg)
                    .text_size(px(13.))
                    .child(
                        gpui_kit::component::Icon::empty()
                            .path("icons/search.svg")
                            .text_color(pal.muted)
                            .size(px(13.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search).appearance(false)),
                    ),
            )
            .child(nav)
    }

    fn render_page(
        &mut self,
        pal: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.page {
            Page::General => self.render_general(pal, cx),
            Page::Extensions => self.render_extensions(pal, window, cx),
            Page::Plugins => self.plugins.clone().into_any_element(),
            Page::Mcp => self.mcp.clone().into_any_element(),
            Page::Models => self.models.clone().into_any_element(),
            Page::Agents => self.render_agents(pal, cx),
            Page::Clipboard => self.render_clipboard(pal, window, cx),
            Page::Snippets => self.snippets.clone().into_any_element(),
            Page::Screenshot => self.render_screenshot(pal, cx),
            Page::Appearance => self.render_appearance(pal, cx),
            Page::About => self.render_about(pal, cx),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let generation = crate::i18n::generation();
        if generation != self.lang_generation {
            self.lang_generation = generation;
            // 渲染中不改别的实体（搜索框），推迟到本轮结束再刷新。
            cx.defer_in(window, |this, window, cx| this.refresh_language(window, cx));
        }
        let pal = style::palette(window);
        let page = self.render_page(&pal, window, cx);
        // 模型页由「翻译与模型」子任务整页提供，不套标题。
        let titled = self.page != Page::Models;

        let mut content = div()
            .id("settings-content")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(28.))
            .pt(px(16.))
            .pb(px(20.));
        if titled {
            content = content.child(widgets::page_title(self.page.title(), &pal));
        }
        content = content.child(page);
        if let Some(error) = &self.error {
            content = content.child(
                div()
                    .mt(px(8.))
                    .child(widgets::error_text(error.clone(), &pal)),
            );
        }

        div()
            .id("settings")
            .flex()
            .size_full()
            .bg(pal.window)
            .text_color(pal.fg)
            .text_size(px(13.))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                // 没有菜单栏菜单，⌘W 关窗要自己处理。
                let keystroke = &event.keystroke;
                if keystroke.modifiers.platform && keystroke.key == "w" {
                    cx.stop_propagation();
                    window.remove_window();
                }
            }))
            .child(self.render_sidebar(&pal, cx))
            .child(content)
    }
}
