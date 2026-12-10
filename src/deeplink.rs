//! 深链接 `helmp://`：脚本、快捷指令、Alfred / Raycast 工作流和端到端验收都能直接调出 Helmp。
//!
//! ```text
//! helmp://show[?q=文字]          唤起面板，可带查询
//! helmp://scope/<id>[?q=文字]    进入某个扩展（translate、clipboard、agents）
//! helmp://settings[/<页面>]      打开设置（general、extensions、models、agents、clipboard、screenshot、appearance、about）
//! helmp://hide                   收起面板
//! helmp://plugin/<插件 id>/<命令 id>[?q=文字]
//!                                调用插件命令：只打开链接的命令直接执行；要输入内容的命令
//!                                打开面板并进入这个命令的范围（q 作为输入），其余只显示出来，都等用户回车
//! helmp://install-plugin?id=<插件 id>
//!                                从插件中心安装（落地页的「在 Helmp 中安装」按钮）：下载并校验后打开
//!                                设置 › 插件，定位到这个插件并显示权限确认卡片；从不自动启用
//! helmp://add-plugin-source?url=<地址>[&name=<名字>]
//!                                打开设置 › 插件，把自定义插件源预填进「添加插件源」表单；用户点「添加」才会加上。
//!                                地址必须是 https；链接里带令牌类参数（token、header 等）的一律不认
//! ```
//!
//! 验收专用：设置了环境变量 `HELMP_SNAPSHOT_DIR` 时，`helmp://debug/snapshot?q=名字` 把 Helmp
//! 当前可见的每个窗口截成 `<目录>/<名字>-<窗口号>.png`（截图子进程沿用 Helmp 的录屏授权）。
//! 没设这个变量时该链接不被识别，普通用户用不到。

use std::sync::mpsc;
use std::time::Duration;

use gpui_kit::{App, Application, AsyncApp};

use crate::launcher::LauncherHandle;
use crate::settings::Page;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Show { query: Option<String> },
    Scope { id: String, query: Option<String> },
    Settings { page: Option<Page> },
    Hide,
    Plugin {
        plugin: String,
        command: String,
        query: Option<String>,
    },
    InstallPlugin { id: String },
    AddPluginSource { url: String, name: String },
    Snapshot { name: String },
}

/// 解析一个 `helmp://` 链接；不认识的返回 None（由调用方打印原因）。
pub fn parse(url: &str) -> Option<Link> {
    let rest = url.strip_prefix("helmp://")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| percent_decode(value))
            .filter(|value| !value.is_empty())
    };
    // 链接可能来自任意网页：带进来的查询不能自带「 !」（跳过危险命令的确认页，见 `strip_confirmation`），
    // 否则 `helmp://show?q=关机 !` 之后一次回车就直接关机。
    let q = param("q").map(|mut q| {
        while let Some(rest) = crate::providers::strip_confirmation(&q) {
            q = rest.to_string();
        }
        q
    });
    if let Some(rest) = path.trim_matches('/').strip_prefix("plugin/") {
        let (plugin, command) = rest.split_once('/')?;
        let valid = |part: &str| !part.is_empty() && !part.contains('/');
        return (valid(plugin) && valid(command)).then(|| Link::Plugin {
            plugin: plugin.to_string(),
            command: command.to_string(),
            query: q,
        });
    }
    let mut parts = path.trim_matches('/').split('/');
    let (action, target) = (parts.next()?, parts.next());
    // 多出来的路径段不认：`settings/models/x` 不是「打开模型设置」。
    if parts.next().is_some() {
        return None;
    }
    match (action, target) {
        ("show" | "", None) => Some(Link::Show { query: q }),
        ("scope", Some(id)) if !id.is_empty() => Some(Link::Scope {
            id: id.to_string(),
            query: q,
        }),
        ("settings", None) => Some(Link::Settings { page: None }),
        ("settings", Some(slug)) => Page::ALL
            .into_iter()
            .find(|page| format!("{page:?}").eq_ignore_ascii_case(slug))
            .map(|page| Link::Settings { page: Some(page) }),
        ("hide", None) => Some(Link::Hide),
        // id 必须是合法的插件 id：网页里的链接不能借这里塞进别的东西。
        ("install-plugin", None) => param("id")
            .filter(|id| crate::providers::plugins::manifest::valid_id(id))
            .map(|id| Link::InstallPlugin { id }),
        // 令牌只能由用户自己在设置里填：网页里的链接带上任何别的参数都不认，免得把令牌、
        // 请求头之类的东西塞进来。地址先按插件源的规则检查（https、不带用户名密码和查询串）。
        ("add-plugin-source", None)
            if query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .all(|pair| matches!(pair.split('=').next(), Some("url" | "name"))) =>
        {
            let url = param("url")
                .and_then(|url| crate::providers::plugins::sources::normalize_url(&url).ok())?;
            let name = param("name").unwrap_or_default();
            let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
            Some(Link::AddPluginSource { url, name })
        }
        ("debug", Some("snapshot")) if snapshot_dir().is_some() => Some(Link::Snapshot {
            name: q.unwrap_or_else(|| "snapshot".into()),
        }),
        _ => None,
    }
}

/// `%XX` 与 `+` 解码；非法转义原样保留，结果按 UTF-8 宽松解码。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (byte, hex) {
            (b'%', Some(value)) => {
                out.push(value);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            _ => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 在 `run` 之前注册：系统送来的 URL 先进通道，等应用起来后由 [`install`] 在主线程处理。
pub fn listen(app: &Application) -> mpsc::Receiver<Vec<String>> {
    let (tx, rx) = mpsc::channel();
    app.on_open_urls(move |urls| {
        let _ = tx.send(urls);
    });
    rx
}

pub fn install(rx: mpsc::Receiver<Vec<String>>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            while let Ok(urls) = rx.try_recv() {
                for url in urls {
                    crate::trace::log(format!("deeplink {url}"));
                    match parse(&url) {
                        Some(link) => cx.update(|cx| open(link, cx)),
                        None => eprintln!("helmp: 不认识的链接 {url}"),
                    }
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
    })
    .detach();
}

pub fn open(link: Link, cx: &mut App) {
    match link {
        Link::Show { query } => LauncherHandle::update(cx, |launcher, window, cx| {
            launcher.show(window, cx);
            if let Some(query) = query {
                // `q` 是主搜索的输入：面板上次停在某个扩展里（如剪贴板）时，不回到主搜索就会在那个扩展里搜。
                launcher.reset_view(window, cx);
                launcher.set_query(&query, window, cx);
            }
        }),
        Link::Scope { id, query } => LauncherHandle::update(cx, |launcher, window, cx| {
            launcher.open_scope_with(&id, query.unwrap_or_default(), window, cx)
        }),
        // 设置窗口会读引擎等全局状态，放到下一轮，避开任何正在进行的实体更新。
        Link::Settings { page } => cx.defer(move |cx| match page {
            Some(page) => crate::settings::open_page(cx, page),
            None => crate::settings::open(cx),
        }),
        Link::Hide => LauncherHandle::update(cx, |launcher, window, cx| launcher.hide(window, cx)),
        Link::Plugin {
            plugin,
            command,
            query,
        } => LauncherHandle::update(cx, |launcher, window, cx| {
            let q = query.unwrap_or_default();
            match crate::providers::plugins::link_target(&plugin, &command, &q) {
                Ok(target) if target.run_now => launcher.run_item(target.item, window, cx),
                // 与在面板里选中命令按 Tab 一样进入它的范围，q 是范围里的输入（flomo 的正文、gh 的仓库名）。
                Ok(crate::providers::plugins::LinkTarget {
                    scope: Some(scope), ..
                }) => {
                    launcher.show(window, cx);
                    launcher.reset_view(window, cx);
                    launcher.open_scope_with(&scope, q, window, cx);
                }
                Ok(target) => {
                    launcher.show(window, cx);
                    launcher.reset_view(window, cx);
                    launcher.set_query(&target.query, window, cx);
                }
                Err(reason) => {
                    eprintln!("helmp: 深链接 plugin/{plugin}/{command}：{reason}");
                    launcher.show(window, cx);
                }
            }
        }),
        // 安装要联网，放到设置页里在后台做；结果（或失败原因）显示在插件页上。
        Link::InstallPlugin { id } => cx.defer(move |cx| crate::settings::install_plugin(cx, &id)),
        Link::AddPluginSource { url, name } => {
            cx.defer(move |cx| crate::settings::add_plugin_source(cx, &url, &name))
        }
        Link::Snapshot { name } => snapshot(&name),
    }
}

fn snapshot_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HELMP_SNAPSHOT_DIR").map(Into::into)
}

/// 截下本进程每个可见窗口（含面板、设置、引导），文件名里的名字只保留安全字符。
fn snapshot(name: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    let (Some(dir), Some(mtm)) = (snapshot_dir(), MainThreadMarker::new()) else {
        return;
    };
    let name: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    for window in NSApplication::sharedApplication(mtm).windows() {
        if !window.isVisible() {
            continue;
        }
        let number = window.windowNumber();
        let path = dir.join(format!("{name}-{number}.png"));
        // 按窗口号截（-l）在新系统上对本进程的面板会失败，改按窗口所在区域截。
        // AppKit 坐标原点在主屏左下角，screencapture -R 的原点在左上角。
        let frame = window.frame();
        let screen_height = objc2_app_kit::NSScreen::screens(mtm)
            .firstObject()
            .map(|screen| screen.frame().size.height)
            .unwrap_or_default();
        let top = screen_height - frame.origin.y - frame.size.height;
        let rect = format!(
            "{},{},{},{}",
            frame.origin.x.round(),
            top.round(),
            frame.size.width.round(),
            frame.size.height.round()
        );
        let result = std::process::Command::new("screencapture")
            .args(["-x", "-R", &rect])
            .arg(&path)
            .output();
        let outcome = match result {
            Ok(out) if out.status.success() => "ok".to_string(),
            Ok(out) => format!("失败：{}", String::from_utf8_lossy(&out.stderr).trim()),
            Err(err) => format!("启动失败：{err}"),
        };
        crate::trace::log(format!("snapshot {} → {outcome}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_links() {
        // README 和 docs 里写给用户的链接，必须都能解析成对应动作。
        assert_eq!(
            parse("helmp://show?q=%E5%BE%AE%E4%BF%A1"),
            Some(Link::Show {
                query: Some("微信".into())
            })
        );
        assert_eq!(parse("helmp://"), Some(Link::Show { query: None }));
        assert_eq!(
            parse("helmp://scope/translate?q=hello+world"),
            Some(Link::Scope {
                id: "translate".into(),
                query: Some("hello world".into())
            })
        );
        assert_eq!(
            parse("helmp://settings/extensions"),
            Some(Link::Settings {
                page: Some(Page::Extensions)
            })
        );
        assert_eq!(parse("helmp://settings"), Some(Link::Settings { page: None }));
        assert_eq!(parse("helmp://hide"), Some(Link::Hide));
        assert_eq!(
            parse("helmp://plugin/dev.helmp.quicklinks/npm?q=react%20dom"),
            Some(Link::Plugin {
                plugin: "dev.helmp.quicklinks".into(),
                command: "npm".into(),
                query: Some("react dom".into())
            })
        );
        assert_eq!(
            parse("helmp://plugin/dev.helmp.flomo/memo"),
            Some(Link::Plugin {
                plugin: "dev.helmp.flomo".into(),
                command: "memo".into(),
                query: None
            })
        );
    }

    #[test]
    fn install_plugin_links_need_a_valid_plugin_id() {
        // 落地页的「在 Helmp 中安装」按钮；id 不合法（空、带路径、带空格）时不认，避免网页借链接塞入别的内容。
        assert_eq!(
            parse("helmp://install-plugin?id=dev.helmp.flomo"),
            Some(Link::InstallPlugin {
                id: "dev.helmp.flomo".into()
            })
        );
        assert_eq!(
            parse("helmp://install-plugin/?id=com.example.memo&from=site"),
            Some(Link::InstallPlugin {
                id: "com.example.memo".into()
            })
        );
        for url in [
            "helmp://install-plugin",
            "helmp://install-plugin?id=",
            "helmp://install-plugin?id=..%2F..%2Fx",
            "helmp://install-plugin?id=Evil%20Id",
            "helmp://install-plugin/extra?id=dev.helmp.flomo",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }

    #[test]
    fn add_plugin_source_links_only_prefill_and_never_carry_tokens() {
        // 网页上的链接只能把地址和名字带进添加表单（用户确认后才添加），不能夹带令牌或请求头。
        assert_eq!(
            parse("helmp://add-plugin-source?url=https%3A%2F%2Fplugins.example.com%2Fteam&name=Team+Plugins"),
            Some(Link::AddPluginSource {
                url: "https://plugins.example.com/team/".into(),
                name: "Team Plugins".into()
            })
        );
        assert_eq!(
            parse("helmp://add-plugin-source?url=https://plugins.example.com/"),
            Some(Link::AddPluginSource {
                url: "https://plugins.example.com/".into(),
                name: String::new()
            })
        );
        for url in [
            "helmp://add-plugin-source",
            "helmp://add-plugin-source?name=Team",
            "helmp://add-plugin-source?url=http://plugins.example.com/",
            "helmp://add-plugin-source?url=https://plugins.example.com/&token=abc",
            "helmp://add-plugin-source?url=https://plugins.example.com/&header=X-Key",
            "helmp://add-plugin-source?url=https%3A%2F%2Fplugins.example.com%2F%3Ftoken%3Dabc",
            "helmp://add-plugin-source?url=https://user:pw@plugins.example.com/",
            "helmp://add-plugin-source/extra?url=https://plugins.example.com/",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }

    #[test]
    fn unknown_links_are_rejected_not_guessed() {
        // 拼错的页面或动作不能悄悄退化成别的操作（比如打开设置首页）。
        for url in [
            "helmp://settings/nope",
            "helmp://settings/models/extra",
            "helmp://scope/clipboard/extra",
            "helmp://hide/now/please",
            "helmp://scope/",
            "helmp://launch",
            "helmp://plugin/dev.helmp.flomo",
            "helmp://plugin//memo",
            "helmp://plugin/dev.helmp.flomo/memo/extra",
            "https://example.com",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }

    #[test]
    fn links_cannot_pre_confirm_dangerous_commands() {
        // 查询末尾的「 !」是用户自己打出来跳过确认页的；网页里的链接带上它，回车一次就清空废纸篓 / 关机。
        assert_eq!(
            parse("helmp://show?q=shutdown%20!"),
            Some(Link::Show { query: Some("shutdown".into()) })
        );
        assert_eq!(
            parse("helmp://show?q=empty+trash+!+!"),
            Some(Link::Show { query: Some("empty trash".into()) })
        );
        assert_eq!(
            parse("helmp://plugin/dev.helmp.flomo/memo?q=hi%20!"),
            Some(Link::Plugin {
                plugin: "dev.helmp.flomo".into(),
                command: "memo".into(),
                query: Some("hi".into()),
            })
        );
        // 正常句子里的感叹号不受影响。
        assert_eq!(
            parse("helmp://scope/translate?q=Hello!"),
            Some(Link::Scope { id: "translate".into(), query: Some("Hello!".into()) })
        );
    }

    #[test]
    fn snapshot_link_needs_the_env_switch() {
        // 验收用的截图链接不能被普通用户（或网页里的链接）触发。
        if std::env::var_os("HELMP_SNAPSHOT_DIR").is_none() {
            assert_eq!(parse("helmp://debug/snapshot?q=x"), None);
        }
    }

    #[test]
    fn malformed_escapes_are_kept_verbatim() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%zzb"), "a%zzb");
    }
}
