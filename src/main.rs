//! Helmp：macOS 原生启动器（读作 help me）。
//!
//! `huan`                   启动图形界面（⌥Space 唤起）
//! `helmp query <text>`      无头查询，见 `cli.rs`
//! `HELMP_SELF_TEST=1 helmp`  图形界面自检：程序化 show → 查询 → hide 后退出

mod capture;
mod cli;
mod config;
mod deeplink;
mod dock;
mod effects;
mod engine;
mod history;
mod hotkey;
mod i18n;
mod icons;
mod launcher;
mod matcher;
mod mcp;
mod menubar;
mod models;
mod motion;
mod onboarding;
mod panel;
mod paths;
mod permissions;
mod provider;
mod providers;
mod settings;
mod style;
mod switcher;
mod telemetry;
mod trace;
mod updates;

use gpui_kit::assets::AllAssets;
use gpui_kit::*;

use engine::Engine;
use launcher::{COMPACT_SIZE, Launcher, LauncherHandle};

fn main() {
    // 先定语言：CLI 输出与图形界面都按它取文案。
    i18n::init();
    let engine = Engine::new(providers::all());

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(result) = cli::run(&engine, &args) {
        if let Err(err) = result {
            eprintln!("helmp: {err:#}");
            std::process::exit(1);
        }
        return;
    }

    // 未捕获 panic 上报 Sentry；guard 活到进程结束（设置里可关，见 telemetry.rs）。
    let _sentry = telemetry::init();
    engine.start_in_background();
    run_gui(engine);
}

fn run_gui(engine: Engine) {
    // 完整 Lucide 图标集：插件按名字引用符号图标（`Icon::Symbol { name: "scan-text", .. }`）。
    let app = gpui_kit::application().with_assets(AllAssets);
    // 系统在 App 启动前就可能送来 URL（用 helmp:// 链接冷启动），必须在 run 之前注册。
    let links = deeplink::listen(&app);
    // Helmp 已在运行时再次打开它（双击 App、`open -a Helmp`）：直接唤起面板（引导没做完则回到引导）。
    app.on_reopen(onboarding::reopen);
    app.run(move |cx| {
            // 菜单栏工具型 App：不进 Dock、不参与 ⌘Tab。
            cx.set_activation_policy(ActivationPolicy::Accessory);
            gpui_kit::init(cx);

            let bounds = Bounds::centered(None, COMPACT_SIZE, cx);
            let options = WindowOptions {
                kind: WindowKind::PopUp,
                titlebar: None,
                focus: true,
                show: false,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                // 毛玻璃由 panel::install_glass 垫的 NSVisualEffectView 提供，GPUI 只画半透明内容。
                window_background: WindowBackgroundAppearance::Transparent,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };

            // 不用 gpui_kit::open_window：它的 Root 会铺一层不透明的主题底色，盖住毛玻璃。
            let mut launcher = None;
            let window: AnyWindowHandle = cx
                .open_window(options, |window, cx| {
                    let view = cx.new(|cx| Launcher::new(engine, window, cx));
                    launcher = Some(view.clone());
                    cx.new(|cx| gpui_kit::base::Root::new(view, window, cx).bg(transparent_black()))
                })
                .expect("failed to open launcher window")
                .into();
            let launcher = launcher.expect("launcher view not built");
            window
                .update(cx, |_, window, _| {
                    panel::install_glass(window);
                    panel::make_activating(window);
                })
                .expect("launcher window gone");
            cx.set_global(LauncherHandle {
                window,
                launcher: launcher.clone(),
            });
            cx.set_global(engine::EngineGlobal(launcher.read(cx).engine()));

            let notes_demo = std::env::var_os("HELMP_SELF_TEST_NOTES_DEMO").is_some();
            let notes_recover = std::env::var_os("HELMP_SELF_TEST_NOTES_RECOVER").is_some();
            let quiet_self_test = std::env::var_os("HELMP_SELF_TEST_NOTES_QUIT").is_some()
                || notes_demo
                || notes_recover;
            // 退出时进程直接结束、不会走到 Sentry guard 的 drop：同步冲刷 debounce 内的便签编辑，并把排队的错误发完。
            // 要在下面第一个可能 `cx.quit()` 的地方（热键注册失败）之前注册，否则那次上报发不出去。
            cx.on_app_quit(|cx| {
                // 插件定时脚本在自己的进程组里：不结束它们就会在 Helmp 退出后留在后台。
                providers::plugins::schedule::stop_all();
                // MCP 服务器子进程同理：不等它们自己发现 stdin 关了。
                providers::mcp::manager::global().stop_all();
                providers::notes::flush_on_quit(cx);
                // 还在录屏：先停下并等 mp4 写完，不留打不开的半截文件。
                capture::record::stop_for_quit(cx);
                telemetry::flush();
                async {}
            })
            .detach();
            if !quiet_self_test {
                if let Err(err) = hotkey::register_toggle(cx, window, launcher.clone()) {
                    // 大声失败：热键注册不上整个 App 就没有意义。
                    eprintln!("helmp: failed to register global hotkey: {err:#}");
                    telemetry::report("hotkey.register", &err);
                    cx.quit();
                    return;
                }
                menubar::install(cx);
            }
            providers::notes::restore_on_launch(cx);
            telemetry::launched();
            if !quiet_self_test {
                // 自动检查更新的定时、面板命令的检查请求、安装就绪后退出（见 src/updates）。
                updates::start(cx);
                // 插件定时任务（只在 Helmp 运行时触发）与它们发的系统通知（见 providers::plugins::schedule）。
                providers::plugins::notify::install();
                providers::plugins::schedule::start();
                // 插件提供的 App 切换条：按住修饰键弹出（见 src/switcher）。
                switcher::start(cx);
                onboarding::maybe_show(cx);
                settings::system::refresh_login_item(cx);
                deeplink::install(links, cx);
                // coding agent 经 `helmp mcp` 请求执行有副作用的操作时，在面板里问用户（见 src/mcp/ipc.rs）。
                mcp::ipc::serve(cx);
            }

            if notes_demo {
                // 便签录屏演示：便签真的显示在屏幕上（不设 HELMP_SELF_TEST），不注册热键和菜单栏。
                providers::notes::self_test_demo(cx);
            } else if notes_recover {
                notes_recover_self_test(cx);
            } else if let Some(append) = std::env::var_os("HELMP_SELF_TEST_NOTES_QUIT") {
                notes_quit_self_test(cx, append.to_string_lossy().into_owned());
            } else if let Some(query) = std::env::var_os("HELMP_SELF_TEST") {
                self_test(cx, window, launcher, query.to_string_lossy().into_owned());
            }
        });
}

fn notes_quit_self_test(cx: &mut App, append: String) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(20))
            .await;
        let target = cx
            .update(|cx| providers::notes::self_test_begin_edit(0, cx))
            .expect("self-test note window missing");
        // 正文编辑器是原生 NSTextView：按输入法上屏的同一条 insertText 路径写入，
        // 再等它的变更事件经 channel 回到主循环（正常打字也是这条链路）。
        let inserted = cx.update(|cx| providers::notes::self_test_insert_text(&append, cx));
        assert!(inserted, "self-test note editor missing");
        cx.background_executor()
            .timer(std::time::Duration::from_millis(30))
            .await;
        target
            .update(cx, |_, window, cx| window.draw(cx).clear(cx))
            .expect("self-test note window gone");
        let state = cx.update(providers::notes::self_test_debug_state);
        let disk_before_quit = providers::notes::store::path()
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        println!("self-test notes-quit-state: {state}");
        println!(
            "self-test notes-before-quit: {}",
            disk_before_quit.replace('\n', " ")
        );
        // 在 500ms 防抖保存尚未触发前立即退出，验证 main.rs on_app_quit → flush_on_quit 同步落盘。
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// 便签自检（`HELMP_SELF_TEST_NOTES_RECOVER`）：启动时 `notes.json` 读不出（测试把它建成了目录），
/// 新建一张便签后把障碍移走再退出，验证读不出期间的改动没有被丢掉（见 tests/e2e_notes.rs）。
fn notes_recover_self_test(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(20))
            .await;
        cx.update(|cx| {
            providers::notes::handle(
                providers::notes::NotesRequest::Create {
                    text: "读不出期间新建".into(),
                    docked: true,
                    enter_edit: false,
                },
                cx,
            );
        });
        println!(
            "self-test notes-recover save-failed: {}",
            providers::notes::save_failed()
        );
        let path = providers::notes::store::path().expect("notes path");
        std::fs::remove_dir(&path).expect("remove blocking directory");
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// 图形界面自检：在真实窗口里走一遍 show → 逐个查询 → 执行 → hide，把状态打到 stdout 后退出。
///
/// - `HELMP_SELF_TEST`：用 `|` 分隔的查询词，`1` 表示只测显隐。
/// - `HELMP_SELF_TEST_EXEC`：可选，输入这个查询后回车执行第一条结果，并报告面板上的消息。
/// - `HELMP_SELF_TEST_HOTKEY`：可选，执行某个扩展的全局快捷键命令（如 `translate`）。
/// - `HELMP_SELF_TEST_KEYS`：可选，模拟按键序列，每步后报告焦点、表单与结果（见下）。
/// - `HELMP_SELF_TEST_LINK`：可选，处理一个 `helmp://` 深链接（直接交给处理函数，不经系统）。
/// - `HELMP_SELF_TEST_AGENT_CONFIRM`：可选，`<查询>|<结果 id>`，弹出 agent 请求执行的确认页。
/// - `HELMP_SELF_TEST_SETTINGS`：可选，在屏幕外打开设置窗口的某一页（页面名中英文都行），
///   之后的按键、`click:` / `scroll:` 和 `snap:` 都作用于设置窗口。
/// - `HELMP_SELF_TEST_ONBOARDING`：可选，在屏幕外打开引导窗口，之后的 `snap:` 截它。
/// - 截图界面（快捷键 `screenshot` / `screenshot-capture` 或 `HELMP_SELF_TEST_KEYS` 里的操作打开）开着时，
///   按键和鼠标送给它（遮罩 → 识别结果 → 最新的钉图），每步之后多打印一段 `capture=…` 状态。
///   配合 `HELMP_CAPTURE_FIXTURE=<png>` 用一张图代替真实截屏（见 src/capture/freeze.rs）。
fn self_test(cx: &mut App, window: AnyWindowHandle, launcher: Entity<Launcher>, queries: String) {
    use std::time::{Duration, Instant};

    let exec = std::env::var("HELMP_SELF_TEST_EXEC").ok();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let settle = Duration::from_millis(1500);
        // 等 provider 首次索引完成。
        cx.background_executor().timer(Duration::from_secs(3)).await;

        let report = |label: String, cx: &mut AsyncApp| {
            let launcher = launcher.clone();
            window
                .update(cx, move |_, window, cx| {
                    let launcher = launcher.read(cx);
                    println!(
                        "self-test {label}: visible={} window_active={} input_focused={} results={}",
                        launcher.is_visible(),
                        window.is_window_active(),
                        launcher.input_is_focused(window, cx),
                        launcher.items().len(),
                    );
                    for item in launcher.items().iter().take(3) {
                        println!("  {}\t{}\t{}", item.badge, item.title, item.subtitle);
                    }
                    if let Some(message) = launcher.message() {
                        println!("  message: {message}");
                    }
                    // 面板不能有标题栏和红绿灯按钮（见 panel::panel_style_mask）。
                    println!("self-test panel-chrome {label}: {}", panel::chrome_state(window));
                    // 生效的插件主题（没有时是默认配色）。
                    let theme = providers::plugins::theme::current().map_or_else(
                        || "default".to_string(),
                        |active| format!("{} dated={}", active.theme.key, active.dated),
                    );
                    println!("self-test theme {label}: {theme}");
                })
                .expect("launcher window gone");
        };
        let is_active = |cx: &mut AsyncApp| {
            window
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        };

        report("initial".into(), cx);
        if let Ok(rounds) = std::env::var("HELMP_SELF_TEST_FOCUS_LOOP") {
            focus_loop(window, launcher.clone(), &rounds, cx).await;
            cx.update(|cx| cx.quit());
            return;
        }
        // 全局快捷键真实的注册结果（每个快捷键位一项）：确认「截图」「截图识别文字」都各自注册上了。
        println!("self-test hotkeys: {}", hotkey::describe_active());

        // 唤起延迟：从 toggle 到窗口成为 key window。
        let started = Instant::now();
        toggle(window, launcher.clone(), cx);
        while !is_active(cx) && started.elapsed() < Duration::from_secs(2) {
            cx.background_executor().timer(Duration::from_millis(2)).await;
        }
        println!("self-test show-latency: {} ms", started.elapsed().as_millis());
        report("after-show".into(), cx);

        if queries != "1" {
            for query in queries.split('|') {
                set_query(window, launcher.clone(), query, cx);
                cx.background_executor().timer(settle).await;
                report(format!("query {query:?}"), cx);
            }
        }

        if let Some(query) = exec {
            set_query(window, launcher.clone(), &query, cx);
            cx.background_executor().timer(settle).await;
            let launcher_for_exec = launcher.clone();
            window
                .update(cx, move |_, window, cx| {
                    launcher_for_exec.update(cx, |launcher, cx| launcher.execute_selected(window, cx));
                })
                .expect("launcher window gone");
            cx.background_executor().timer(settle).await;
            report(format!("exec {query:?}"), cx);
        }

        // HELMP_SELF_TEST_HOTKEY=<扩展 id>：像按下那个扩展的全局快捷键一样执行它的命令。
        if let Ok(provider) = std::env::var("HELMP_SELF_TEST_HOTKEY") {
            match hotkey::extension_command(&provider) {
                Some(command) => {
                    cx.update(|cx| hotkey::execute(command, cx));
                    cx.background_executor().timer(settle).await;
                    let launcher = launcher.clone();
                    let state = cx.update(capture::debug_state);
                    window
                        .update(cx, move |_, window, cx| {
                            println!(
                                "self-test hotkey {provider}: {} capture={state}",
                                launcher.read(cx).debug_state(window, cx)
                            );
                        })
                        .expect("launcher window gone");
                }
                None => println!("self-test hotkey {provider}: 没有这个扩展的快捷键"),
            }
        }

        // HELMP_SELF_TEST_LINK=<helmp:// 链接>：像系统送来的深链接一样处理（不经 `open`，不会叫起别的 Helmp）。
        if let Ok(url) = std::env::var("HELMP_SELF_TEST_LINK") {
            match deeplink::parse(&url) {
                Some(link) => {
                    cx.update(|cx| deeplink::open(link, cx));
                    cx.background_executor().timer(settle).await;
                    let launcher = launcher.clone();
                    window
                        .update(cx, move |_, window, cx| {
                            println!("self-test link {url}: {}", launcher.read(cx).debug_state(window, cx));
                        })
                        .expect("launcher window gone");
                }
                None => println!("self-test link {url}: 不认识的链接"),
            }
        }

        // HELMP_SELF_TEST_AGENT_CONFIRM=<查询>|<结果 id>：弹出 agent 的执行确认页（不经套接字），供截图检查。
        if let Ok(spec) = std::env::var("HELMP_SELF_TEST_AGENT_CONFIRM") {
            cx.update(|cx| mcp::ipc::present_for_self_test(&spec, cx));
            cx.background_executor().timer(settle).await;
            report("agent-confirm".into(), cx);
        }

        // HELMP_SELF_TEST_SETTINGS=<页面名>：在屏幕外打开设置窗口的这一页（不激活、不抢焦点），
        // 之后的按键、点击、滚动和截图都作用于设置窗口。
        let mut target = window;
        if let Ok(name) = std::env::var("HELMP_SELF_TEST_SETTINGS") {
            match settings::Page::from_name(&name) {
                Some(page) => {
                    cx.update(|cx| settings::open_page(cx, page));
                    cx.background_executor().timer(settle).await;
                    match cx.update(|cx| settings::window_handle(cx)) {
                        Some(handle) => target = handle,
                        None => println!("self-test 设置窗口没有打开"),
                    }
                }
                None => println!("self-test 没有这个设置页：{name}"),
            }
        }
        // HELMP_SELF_TEST_ONBOARDING=1：在屏幕外打开引导窗口，之后的截图作用于它（同上）。
        if std::env::var_os("HELMP_SELF_TEST_ONBOARDING").is_some() {
            cx.update(onboarding::show);
            cx.background_executor().timer(settle).await;
            match cx.update(|cx| onboarding::window_handle(cx)) {
                Some(handle) => target = handle,
                None => println!("self-test 引导窗口没有打开"),
            }
        }
        let settings_target = target;

        // HELMP_SELF_TEST_KEYS：空格分隔的按键（GPUI 写法，如 `tab`、`up`、`cmd-k`），`~文字` 逐字输入，
        // `wait:<秒>` 干等，`hotkey:<键位>` 执行一条全局快捷键，`snap:<名字>` 截图（需 `--features readme-shots`，见 docs/images/README.md）。
        // 每步之后打印范围、焦点、表单和结果；最后一步多等一会儿，留给输入即译和模型调用。
        if let Ok(keys) = std::env::var("HELMP_SELF_TEST_KEYS") {
            let tokens: Vec<String> = keys.split_whitespace().map(str::to_string).collect();
            for (ix, token) in tokens.iter().enumerate() {
                if token == "launcher" {
                    providers::notes::self_test_clear();
                    continue;
                }
                if let Some(idx) = token
                    .strip_prefix("note:")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    let ok = cx.update(|cx| providers::notes::self_test_select(idx, cx));
                    println!(
                        "self-test key {token}: ok={ok} {}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                // `note-edit:<序号>`：让第 n 张便签进入编辑（原生编辑器成为第一响应者），之后的按键都打进便签。
                if let Some(idx) = token
                    .strip_prefix("note-edit:")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    // 先收起自检开头唤起的面板：面板失焦隐藏时会把焦点还给之前的 App，便签会跟着失焦退出编辑。
                    if is_active(cx) {
                        toggle(window, launcher.clone(), cx);
                        cx.background_executor().timer(settle).await;
                    }
                    let ok = cx
                        .update(|cx| providers::notes::self_test_begin_edit(idx, cx))
                        .is_some();
                    cx.background_executor().timer(settle).await;
                    println!(
                        "self-test key {token}: ok={ok} {}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                if token == "launcher-show" {
                    providers::notes::self_test_clear();
                    if !is_active(cx) {
                        toggle(window, launcher.clone(), cx);
                    }
                    cx.background_executor().timer(settle).await;
                    report(token.clone(), cx);
                    continue;
                }
                if let Some(raw) = token.strip_prefix("query:") {
                    providers::notes::self_test_clear();
                    let query = raw.replace('_', " ");
                    set_query(window, launcher.clone(), &query, cx);
                    cx.background_executor().timer(settle).await;
                    report(format!("query {query:?}"), cx);
                    continue;
                }
                if token == "notes-dock-all" {
                    cx.update(providers::notes::dock_all);
                    cx.background_executor().timer(settle).await;
                    println!(
                        "self-test key {token}: {}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                if token == "notes-toggle" {
                    cx.update(providers::notes::toggle_visibility);
                    cx.background_executor().timer(settle).await;
                    println!(
                        "self-test key {token}: {}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                // `screen:<n>`：之后的输入送到第 n 块屏的截图遮罩（多屏夹具，见 HELMP_CAPTURE_FIXTURE_SCREENS）。
                if let Some(ix) = token.strip_prefix("screen:").and_then(|s| s.parse().ok()) {
                    capture::SELF_TEST_SCREEN.store(ix, std::sync::atomic::Ordering::Relaxed);
                    continue;
                }
                // 录制中点停止、排队的任务还没跑就退出（退出钩子同步跑完）。
                if token == "record-quit" {
                    let took = cx.update(capture::record::self_test_quit_after_stop);
                    println!(
                        "self-test key {token}: quit_ms={took} capture={}",
                        cx.update(capture::debug_state)
                    );
                    continue;
                }
                // 只看截图 / 录屏此刻的状态（录制收尾后浮条没了，普通按键不再报它）。
                if token == "capture-debug" {
                    println!("self-test key {token}: capture={}", cx.update(capture::debug_state));
                    continue;
                }
                // 便签原生编辑器（需先 `note-edit:<n>`）：`note-key:<键>` 送一个真实 NSEvent 按键（如 `left`、
                // `shift-alt-right`、`cmd-c`），`note-sel:<起>,<长>` 设选区，`note-mouse:<起>,<止>,<连击>[,shift]`
                // 在两个字符之间按下拖动松开。之后打印选区和正文。
                if let Some(rest) = token.strip_prefix("note-key:") {
                    let is_key = match note_key_event(rest) {
                        Some((code, chars, flags)) => cx.update(|cx| {
                            providers::notes::self_test_with_editor(cx, |e| e.self_test_key(code, &chars, flags))
                        }),
                        None => {
                            println!("self-test key {token}: 不认识的键");
                            continue;
                        }
                    };
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                    print_note_editor(token, is_key, cx);
                    continue;
                }
                if let Some(rest) = token.strip_prefix("note-sel:") {
                    let n: Vec<usize> = rest.split(',').filter_map(|s| s.parse().ok()).collect();
                    if let [at, len] = n[..] {
                        cx.update(|cx| providers::notes::self_test_with_editor(cx, |e| e.select_for_test(at, len)));
                    }
                    print_note_editor(token, None, cx);
                    continue;
                }
                if let Some(rest) = token.strip_prefix("note-mouse:") {
                    let parts: Vec<&str> = rest.split(',').collect();
                    let n: Vec<usize> = parts.iter().filter_map(|s| s.parse().ok()).collect();
                    if let [from, to, clicks, ..] = n[..] {
                        let shift = parts.contains(&"shift");
                        cx.update(|cx| {
                            providers::notes::self_test_with_editor(cx, |e| {
                                e.self_test_mouse(from, to, isize::try_from(clicks).unwrap_or(1), shift)
                            })
                        });
                    }
                    cx.background_executor().timer(Duration::from_millis(900)).await;
                    print_note_editor(token, None, cx);
                    continue;
                }
                if token == "notes-debug" {
                    println!(
                        "self-test key {token}: {}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                // 截图界面或选中便签开着时，输入都给它。
                let target = cx
                    .update(capture::self_test_target)
                    .or_else(|| cx.update(providers::notes::self_test_target))
                    .unwrap_or(settings_target);
                let on_other_window = target != window;
                // `hid-vk:<虚拟键码>`：从 HID 层按一下这个键（不带修饰键），用来触发全局快捷键
                // （如 F19 = 80）。只用没有文字的功能键，免得打进别的 App。
                if let Some(code) = token.strip_prefix("hid-vk:").and_then(|s| s.parse().ok()) {
                    if let Err(err) = crate::providers::clipboard::macos::post_key_now(code, 0) {
                        println!("self-test {token}: 发键失败：{err:#}");
                    }
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    println!("self-test {token}: hotkeys={}", hotkey::describe_active());
                    continue;
                }
                // `record-real:<秒>`：真的录主屏左上角 800×500 pt 到 `$HELMP_SNAPSHOT_DIR/record-real.mp4`。
                if let Some(secs) = token.strip_prefix("record-real:").and_then(|s| s.parse().ok()) {
                    let dir = std::env::var_os("HELMP_SNAPSHOT_DIR").unwrap_or_else(|| ".".into());
                    let path = std::path::Path::new(&dir).join("record-real.mp4");
                    let rect = capture::geometry::Rect::new(0.0, 0.0, 800.0, 500.0);
                    match capture::record::self_test_real(&path, rect, secs, cx).await {
                        Ok(()) => println!("self-test {token}: {}", path.display()),
                        Err(err) => println!("self-test {token}: 失败：{err:#}"),
                    }
                    continue;
                }
                // `wait:<秒>`：干等，留给慢操作（如图片 OCR）跑完。
                if let Some(secs) = token.strip_prefix("wait:").and_then(|s| s.parse().ok()) {
                    cx.background_executor().timer(Duration::from_secs(secs)).await;
                    // 截图界面开着时报告等完之后的状态（识别结果就是这时出来的）。
                    if on_other_window && cx.update(capture::self_test_target).is_some() {
                        let state = cx.update(capture::debug_state);
                        println!("self-test key {token}: capture={state}");
                    } else if !on_other_window {
                        // 面板上什么都不按、只看当前状态（如空输入时的占位文字）。
                        let launcher = launcher.clone();
                        window
                            .update(cx, move |_, window, cx| {
                                println!(
                                    "self-test key {token}: {}",
                                    launcher.read(cx).debug_state(window, cx)
                                );
                            })
                            .expect("launcher window gone");
                    }
                    continue;
                }
                // `hotkey:<键位>`：在这一步像按下那条全局快捷键一样执行（如录制中再按一次区域录屏停止）。
                if let Some(slot) = token.strip_prefix("hotkey:") {
                    match hotkey::extension_command(slot) {
                        Some(command) => cx.update(|cx| hotkey::execute(command, cx)),
                        None => println!("self-test key {token}: 没有这个快捷键"),
                    }
                    cx.background_executor().timer(settle).await;
                    let state = cx.update(capture::debug_state);
                    println!("self-test key {token}: capture={state}");
                    continue;
                }
                // `click:<x>,<y>` 在窗口坐标处单击；`scroll:<x>,<y>,<dy>` 在那里滚动（dy 为负 = 往下翻）。
                let numbers = |rest: &str| -> Vec<f32> {
                    rest.split(',').filter_map(|n| n.trim().parse().ok()).collect()
                };
                // `dclick:<x>,<y>` 双击，`rclick:<x>,<y>` 右键单击，`drag:<x1>,<y1>,<x2>,<y2>` 按住左键拖动（截图框选）。
                let click = [("click:", MouseButton::Left, 1), ("dclick:", MouseButton::Left, 2), ("rclick:", MouseButton::Right, 1)]
                    .into_iter()
                    .find_map(|(prefix, button, count)| {
                        token.strip_prefix(prefix).map(|rest| (rest, button, count))
                    });
                let pointer = if let Some((rest, button, click_count)) = click {
                    match numbers(rest)[..] {
                        [x, y] => {
                            let position = point(px(x), px(y));
                            let down = MouseDownEvent {
                                button,
                                position,
                                click_count,
                                ..Default::default()
                            };
                            let up = MouseUpEvent {
                                button,
                                position,
                                click_count,
                                ..Default::default()
                            };
                            // 先把鼠标挪过去：悬停状态按上一帧的鼠标位置算，有的控件只认悬停中的点击。
                            let hover = MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers: Modifiers::default(),
                            };
                            Some(vec![
                                PlatformInput::MouseMove(hover),
                                PlatformInput::MouseDown(down),
                                PlatformInput::MouseUp(up),
                            ])
                        }
                        _ => None,
                    }
                } else if let Some(rest) = token.strip_prefix("drag:") {
                    match numbers(rest)[..] {
                        [x1, y1, x2, y2] => {
                            let from = point(px(x1), px(y1));
                            let to = point(px(x2), px(y2));
                            let moved = |position| {
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    pressed_button: Some(MouseButton::Left),
                                    modifiers: Modifiers::default(),
                                })
                            };
                            Some(vec![
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: from,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                moved(point(px((x1 + x2) / 2.), px((y1 + y2) / 2.))),
                                moved(to),
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: to,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                            ])
                        }
                        _ => None,
                    }
                } else if let Some(rest) = token.strip_prefix("scroll:") {
                    match numbers(rest)[..] {
                        [x, y, dy] => Some(vec![PlatformInput::Scroll(ScrollEvent {
                            position: point(px(x), px(y)),
                            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                            ..Default::default()
                        })]),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(events) = pointer {
                    let is_drag = token.starts_with("drag:");
                    let drag_start_origin = if is_drag {
                        target.update(cx, |_, window, _| window.bounds().origin).ok()
                    } else {
                        None
                    };
                    // 上一步若是按键（如文字框里回车落字），屏幕外的窗口还停在按键前那一帧，
                    // 命中测试会按旧画面算：先补画一帧。
                    let _ = target.update(cx, |_, window, cx| window.draw(cx).clear(cx));
                    for mut event in events {
                        // 屏幕外的窗口系统不驱动重绘：每个事件后手动画一帧，按下 / 抬起之间的
                        // 状态（开关等控件靠它判断一次完整的点击）才会更新。
                        // 点击可能关掉这个窗口（截图工具栏的「复制」），之后的事件就不用再送了。
                        let alive = target
                            .update(cx, |_, window, cx| {
                                // 可移动窗口（便签）在拖动中原点会变，把初始窗口内坐标换算成当下窗口内坐标。
                                if let Some(start_origin) = drag_start_origin {
                                    let delta = start_origin - window.bounds().origin;
                                    match &mut event {
                                        PlatformInput::MouseMove(ev) => ev.position += delta,
                                        PlatformInput::MouseUp(ev) => ev.position += delta,
                                        _ => {}
                                    }
                                }
                                window.dispatch_event(event, cx);
                                window.draw(cx).clear(cx);
                            })
                            .is_ok();
                        cx.background_executor().timer(Duration::from_millis(80)).await;
                        if !alive {
                            break;
                        }
                    }
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    if on_other_window {
                        let state = cx.update(capture::debug_state);
                        let notes_state = cx.update(providers::notes::self_test_debug_state);
                        println!("self-test key {token}: capture={state} notes={notes_state}");
                    } else {
                        // 点在面板上（如双击剪贴板条目）：报告面板状态。
                        let launcher = launcher.clone();
                        window
                            .update(cx, move |_, window, cx| {
                                println!(
                                    "self-test key {token}: {}",
                                    launcher.read(cx).debug_state(window, cx)
                                );
                            })
                            .expect("launcher window gone");
                    }
                    continue;
                }
                // `snap:<名字>`：把面板此刻的画面存成 `$HELMP_SNAPSHOT_DIR/<名字>.png`（README 配图）。
                if let Some(name) = token.strip_prefix("snap:") {
                    let dir = std::env::var_os("HELMP_SNAPSHOT_DIR").unwrap_or_else(|| ".".into());
                    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
                    // 截图窗口（钉图等）：立即截，不等——缩放百分比这类提示一秒内就会消失。
                    let capture_window = on_other_window
                        && cx.update(capture::self_test_target) == Some(target);
                    // 面板在屏幕外时系统不驱动重绘：手动画几帧，让图标（先生成 PNG、再异步解码）加载出来再截。
                    for _ in 0..if capture_window { 0 } else { 2 } {
                        target
                            .update(cx, |_, window, cx| {
                                // 把鼠标「挪」出窗口，免得启动时光标所在的那一行带着悬停高亮
                                // （没有详情栏的列表铺满整个面板，挪到面板里哪儿都可能压着一行）。
                                let rest = MouseMoveEvent {
                                    position: point(px(-10.), px(-10.)),
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                };
                                window.dispatch_event(PlatformInput::MouseMove(rest), cx);
                                window.draw(cx).clear(cx)
                            })
                            .expect("launcher window gone");
                        cx.background_executor().timer(settle).await;
                    }
                    target
                        .update(cx, move |_, window, cx| {
                            match panel::snapshot(window, cx, &path) {
                                Ok(()) => println!("self-test snap {}", path.display()),
                                Err(err) => println!("self-test snap {} 失败：{err:#}", path.display()),
                            }
                            // GPUI 只画得出它自己那层：截图窗口垫在下面的图片另存为 `<名字>-underlay.png`。
                            #[cfg(feature = "readme-shots")]
                            if capture_window {
                                let underlay = path.with_file_name(format!(
                                    "{}-underlay.png",
                                    path.file_stem().unwrap_or_default().to_string_lossy()
                                ));
                                match capture::snapshot_underlay(window, &underlay) {
                                    Ok(()) => println!("self-test snap {}", underlay.display()),
                                    Err(err) => println!("self-test snap {} 失败：{err:#}", underlay.display()),
                                }
                            }
                        })
                        .expect("launcher window gone");
                    continue;
                }
                if token == "native-esc" {
                    let _ = target.update(cx, |_, window, _| send_native_key(window, '\x1b'));
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                    println!(
                        "self-test key {token}: notes={}",
                        cx.update(providers::notes::self_test_debug_state)
                    );
                    continue;
                }
                // `switcher-hold`：从 HID 层按住 ⌥ 等切换条弹出，弹出了再按 ⌥1 选第一个，最后松开；
                // `switcher-chord`：按下 ⌥ 马上按 x（像 ⌥Space 这类组合键），切换条不该弹出。
                // 只在面板是 key window 时发键：没被切换条吞掉的键落进 Helmp 自己的搜索框。
                if token == "switcher-hold" || token == "switcher-chord" {
                    use crate::providers::clipboard::macos::post_key_edge;
                    const OPTION_KEY: u16 = 58;
                    const OPTION: u64 = (1 << 19) | 0x20;
                    let key = target
                        .update(cx, |_, window, _| {
                            crate::panel::ns_window(window).is_some_and(|w| w.isKeyWindow())
                        })
                        .unwrap_or(false);
                    if !key {
                        println!("self-test {token}: 面板不是 key window，不发送按键");
                        continue;
                    }
                    let _ = post_key_edge(OPTION_KEY, true, OPTION);
                    if token == "switcher-chord" {
                        cx.background_executor().timer(Duration::from_millis(60)).await;
                        let _ = post_key_edge(7, true, OPTION);
                        let _ = post_key_edge(7, false, OPTION);
                    }
                    cx.background_executor().timer(Duration::from_millis(900)).await;
                    println!("self-test {token} held: {}", switcher::self_test_state());
                    if token == "switcher-hold" && switcher::visible() {
                        let _ = post_key_edge(18, true, OPTION);
                        let _ = post_key_edge(18, false, OPTION);
                        cx.background_executor().timer(Duration::from_millis(600)).await;
                        println!("self-test {token} pressed 1: {}", switcher::self_test_state());
                    }
                    let _ = post_key_edge(OPTION_KEY, false, 0);
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    println!("self-test {token} released: {}", switcher::self_test_state());
                    continue;
                }
                if let Some(keys) = token.strip_prefix("native:") {
                    // 构造真实的 NSEvent 按键交给目标窗口：和物理键盘一样经过第一响应者、
                    // 输入上下文和当前输入法（豆包组字等），用来验证中英文输入法都能打字。
                    // 「_」代表空格，「^」代表回车。需配合 HELMP_SELF_TEST_KEY_WINDOW。
                    for ch in keys.chars() {
                        let _ = target.update(cx, move |_, window, _| send_native_key(window, ch));
                        cx.background_executor().timer(Duration::from_millis(60)).await;
                    }
                } else if let Some(text) = token.strip_prefix('~') {
                    // 文字走窗口的正常输入路径，落到当前有焦点的输入框。
                    for ch in text.chars() {
                        let stroke = gpui_kit::Keystroke {
                            key: ch.to_string(),
                            key_char: Some(ch.to_string()),
                            ..Default::default()
                        };
                        target
                            .update(cx, move |_, window, cx| {
                                window.dispatch_keystroke(stroke, cx);
                            })
                            .expect("launcher window gone");
                        cx.background_executor().timer(Duration::from_millis(30)).await;
                    }
                } else if on_other_window {
                    match gpui_kit::Keystroke::parse(Box::leak(token.clone().into_boxed_str())) {
                        // 窗口可能在这一步里被关掉（截图界面按 Esc），关掉了也不算错。
                        Ok(stroke) => {
                            let _ = target.update(cx, move |_, window, cx| {
                                window.dispatch_keystroke(stroke, cx);
                            });
                        }
                        Err(err) => println!("self-test 不认识的按键 {token:?}：{err}"),
                    }
                } else {
                    // 功能键直接交给面板的按键处理（模拟分发不经过面板的捕获监听）。
                    let stroke = match gpui_kit::Keystroke::parse(Box::leak(token.clone().into_boxed_str())) {
                        Ok(stroke) => stroke,
                        Err(err) => {
                            println!("self-test 不认识的按键 {token:?}：{err}");
                            continue;
                        }
                    };
                    let launcher = launcher.clone();
                    window
                        .update(cx, move |_, window, cx| {
                            launcher.update(cx, |launcher, cx| launcher.simulate_key(stroke, window, cx));
                        })
                        .expect("launcher window gone");
                }
                let wait = if ix + 1 == tokens.len() { settle * 2 } else { Duration::from_millis(600) };
                cx.background_executor().timer(wait).await;
                let launcher = launcher.clone();
                let token = token.clone();
                let state = cx.update(capture::debug_state);
                window
                    .update(cx, move |_, window, cx| {
                        println!(
                            "self-test key {token}: {} capture={state}",
                            launcher.read(cx).debug_state(window, cx)
                        );
                    })
                    .expect("launcher window gone");
            }
        }

        let started = Instant::now();
        toggle(window, launcher.clone(), cx);
        while is_active(cx) && started.elapsed() < Duration::from_secs(2) {
            cx.background_executor().timer(Duration::from_millis(2)).await;
        }
        println!("self-test hide-latency: {} ms", started.elapsed().as_millis());
        report("after-hide".into(), cx);

        // HELMP_SELF_TEST_RESHOW=<秒>：隐藏后等这么久再唤起，检查上次输入是被保留还是清空。
        if let Some(secs) = std::env::var("HELMP_SELF_TEST_RESHOW").ok().and_then(|s| s.parse().ok()) {
            cx.background_executor().timer(Duration::from_secs(secs)).await;
            toggle(window, launcher.clone(), cx);
            cx.background_executor().timer(settle).await;
            let launcher = launcher.clone();
            window
                .update(cx, move |_, _, cx| {
                    println!("self-test reshow after {secs}s: query={:?}", launcher.read(cx).query());
                })
                .expect("launcher window gone");
        }

        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// 自检：反复「叫出面板 → 用真实 HID 按键打一个字 → 收起」，核对每次面板都真的拿到键盘（CARM-340）。
/// `rounds` 是轮数；`HELMP_SELF_TEST_FOCUS_COMMAND` 是 `clipboard`（默认，⇧⌘V 的命令）或 `toggle`（⌥Space）。
/// 每轮打印焦点状态（key / 激活 / 输入上下文 / 是否退回了非激活面板）。需要辅助功能权限与 HELMP_SELF_TEST_KEY_WINDOW。
/// 面板没拿到键盘时绝不发字（免得打进别的 App）。
async fn focus_loop(window: AnyWindowHandle, launcher: Entity<Launcher>, rounds: &str, cx: &mut AsyncApp) {
    use std::time::{Duration, Instant};

    let rounds: u32 = rounds.parse().unwrap_or(30);
    let command = match std::env::var("HELMP_SELF_TEST_FOCUS_COMMAND").as_deref() {
        Ok("toggle") => hotkey::Command::Toggle,
        _ => hotkey::Command::Scope("clipboard"),
    };
    if !permissions::accessibility_trusted() {
        println!("self-test focus: Helmp 没有辅助功能权限，发不了按键");
        return;
    }
    let has_keyboard = |cx: &mut AsyncApp| {
        window
            .update(cx, |_, window, _| panel::has_keyboard(window))
            .unwrap_or(false)
    };
    let mut passed = 0;
    for round in 1..=rounds {
        let started = Instant::now();
        cx.update(|cx| hotkey::execute(command, cx));
        while !has_keyboard(cx) && started.elapsed() < Duration::from_millis(1500) {
            cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        let ready_ms = started.elapsed().as_millis();
        let (visible, scope) =
            launcher.read_with(cx, |launcher, _| (launcher.is_visible(), launcher.scope_id().map(str::to_string)));
        let keyboard = has_keyboard(cx);
        let typed = if keyboard {
            post_hid_key('x');
            cx.background_executor().timer(Duration::from_millis(400)).await;
            launcher.read_with(cx, |launcher, _| launcher.query().ends_with('x'))
        } else {
            false
        };
        let state = window
            .update(cx, |_, window, _| panel::focus_state(window))
            .unwrap_or_default();
        let ok = visible && typed;
        passed += u32::from(ok);
        println!(
            "self-test focus {round}: {} visible={visible} scope={scope:?} keyboard={keyboard} ready={ready_ms}ms typed={typed} {state}",
            if ok { "ok" } else { "FAIL" },
        );
        let launcher = launcher.clone();
        let _ = window.update(cx, move |_, window, cx| {
            launcher.update(cx, |launcher, cx| {
                if launcher.is_visible() {
                    launcher.hide(window, cx);
                }
            })
        });
        cx.background_executor().timer(Duration::from_millis(400)).await;
    }
    println!("self-test focus summary: {passed}/{rounds} ok");
}

/// 自检：从 HID 层发一个真实按键（keyDown + keyUp），和物理键盘一样经过系统输入法（豆包组字等）。
/// 需要 Helmp 有辅助功能权限。安全起见：面板不是 key window 时一律不发，免得键落进用户正在用的 App。
fn send_native_key(window: &mut Window, ch: char) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    if !ns_window.isKeyWindow() {
        println!("self-test native: 面板不是 key window，不发送按键 {ch:?}");
        return;
    }
    post_hid_key(ch);
}

/// 自检 `note-key:` 的键 → (keyCode, 字符, 修饰键)。方向键等功能键和真实键盘一样带 Function 标志。
fn note_key_event(spec: &str) -> Option<(u16, String, objc2_app_kit::NSEventModifierFlags)> {
    use objc2_app_kit::NSEventModifierFlags as F;
    let mut parts: Vec<&str> = spec.split('-').collect();
    let key = parts.pop()?;
    let fk = |c: u32| char::from_u32(c).map(String::from);
    let (code, chars, mut flags) = match key {
        "left" => (123, fk(0xF702)?, F::Function | F::NumericPad),
        "right" => (124, fk(0xF703)?, F::Function | F::NumericPad),
        "down" => (125, fk(0xF701)?, F::Function | F::NumericPad),
        "up" => (126, fk(0xF700)?, F::Function | F::NumericPad),
        "home" => (115, fk(0xF729)?, F::Function),
        "end" => (119, fk(0xF72B)?, F::Function),
        "backspace" => (51, "\u{7f}".into(), F::empty()),
        "delete" => (117, fk(0xF728)?, F::Function),
        key => {
            let ch = key.chars().next().filter(|_| key.chars().count() == 1)?;
            (key_code(ch)?, ch.to_string(), F::empty())
        }
    };
    for m in parts {
        flags |= match m {
            "cmd" => F::Command,
            "shift" => F::Shift,
            "alt" => F::Option,
            "ctrl" => F::Control,
            _ => return None,
        };
    }
    Some((code, chars, flags))
}

fn print_note_editor(token: &str, is_key: Option<bool>, cx: &mut AsyncApp) {
    let state = cx.update(|cx| providers::notes::self_test_with_editor(cx, |e| (e.selection(), e.text())));
    match state {
        Some(((at, len), text)) => {
            println!("self-test key {token}: key={is_key:?} sel={at}+{len} text={text:?}");
        }
        None => println!("self-test key {token}: 没有正在编辑的便签"),
    }
}

fn key_code(ch: char) -> Option<u16> {
    Some(match ch {
        '\x1b' => 53,
        '_' => 49, '^' => 36, '1' => 18, '2' => 19,
        'a' => 0, 's' => 1, 'd' => 2, 'f' => 3, 'h' => 4, 'g' => 5, 'z' => 6, 'x' => 7,
        'c' => 8, 'v' => 9, 'b' => 11, 'q' => 12, 'w' => 13, 'e' => 14, 'r' => 15,
        'y' => 16, 't' => 17, 'o' => 31, 'u' => 32, 'i' => 34, 'p' => 35, 'l' => 37,
        'j' => 38, 'k' => 40, 'n' => 45, 'm' => 46,
        _ => return None,
    })
}

/// 从 HID 层投递一个按键（keyDown + keyUp）。调用方负责确认 key window 是自己的。
fn post_hid_key(ch: char) {
    let Some(code) = key_code(ch) else {
        println!("self-test native: 不支持的键 {ch:?}");
        return;
    };
    if let Err(err) = crate::providers::clipboard::macos::post_key_now(code, 0) {
        println!("self-test native: 发键失败：{err:#}");
    }
}

fn set_query(window: AnyWindowHandle, launcher: Entity<Launcher>, query: &str, cx: &mut AsyncApp) {
    let query = query.to_string();
    window
        .update(cx, move |_, window, cx| {
            launcher.update(cx, |launcher, cx| {
                // 每个查询都从根视图开始，免得上一个查询进入的范围（如「cb 」）吞掉后面的查询。
                launcher.reset_view(window, cx);
                launcher.set_query(&query, window, cx)
            });
        })
        .expect("launcher window gone");
}

fn toggle(window: AnyWindowHandle, launcher: Entity<Launcher>, cx: &mut AsyncApp) {
    window
        .update(cx, |_, window, cx| {
            launcher.update(cx, |launcher, cx| launcher.toggle(window, cx));
        })
        .expect("launcher window gone");
}
