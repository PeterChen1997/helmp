//! 切换条上列哪些 App：正在运行的、程序坞里固定的、用户列的；以及打开 App。

use std::path::{Path, PathBuf};

use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use objc2_foundation::NSString;

use crate::providers::plugins::switcher::{AppEntry, Settings, Source, order};

const FINDER: &str = "/System/Library/CoreServices/Finder.app";

/// 按设置排出这次要显示的 App。`problems` 收集找不到的固定 App（写日志、浮层上提示）。
pub fn list(settings: &Settings, problems: &mut Vec<String>) -> Vec<AppEntry> {
    let running = running();
    let dock = if settings.source == Source::Dock {
        dock()
    } else {
        Vec::new()
    };
    let pinned = if settings.source == Source::Pinned {
        settings
            .apps
            .iter()
            .filter_map(|name| {
                let found = resolve(name, &running);
                if found.is_none() {
                    problems.push(name.clone());
                }
                found
            })
            .collect()
    } else {
        Vec::new()
    };
    order(settings.source, &running, &dock, &pinned)
}

/// 正在运行、有程序坞图标的 App（`NSApplicationActivationPolicyRegular`），按启动顺序，不含 Helmp 自己。
pub fn running() -> Vec<AppEntry> {
    let own = std::process::id();
    objc2::rc::autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .runningApplications()
            .iter()
            .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
            .filter(|app| u32::try_from(app.processIdentifier()).ok() != Some(own))
            .filter_map(|app| {
                let path = app.bundleURL()?.path()?.to_string();
                let name = app
                    .localizedName()
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| stem(&path));
                Some(AppEntry {
                    name,
                    path,
                    running: true,
                })
            })
            .collect()
    })
}

/// 程序坞左半边：访达，加上固定在程序坞里的 App（`com.apple.dock` 的 `persistent-apps`）。
pub fn dock() -> Vec<AppEntry> {
    let mut out = vec![AppEntry {
        name: crate::i18n::tr("访达", "Finder").into(),
        path: FINDER.into(),
        running: false,
    }];
    let Ok(home) = crate::paths::home_dir() else {
        return out;
    };
    let plist = home.join("Library/Preferences/com.apple.dock.plist");
    match plist::Value::from_file(&plist) {
        Ok(value) => out.extend(dock_apps(&value)),
        Err(err) => eprintln!("helmp: 切换条读不到程序坞设置 {}：{err}", plist.display()),
    }
    out
}

/// 从程序坞设置里取固定的 App（路径存在的才要）。
fn dock_apps(value: &plist::Value) -> Vec<AppEntry> {
    let Some(items) = value
        .as_dictionary()
        .and_then(|dict| dict.get("persistent-apps"))
        .and_then(plist::Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let tile = item.as_dictionary()?.get("tile-data")?.as_dictionary()?;
            let url = tile
                .get("file-data")?
                .as_dictionary()?
                .get("_CFURLString")?
                .as_string()?;
            let path = file_url_path(url)?;
            if !Path::new(&path).exists() {
                return None;
            }
            let name = tile
                .get("file-label")
                .and_then(plist::Value::as_string)
                .map(String::from)
                .unwrap_or_else(|| stem(&path));
            Some(AppEntry {
                name,
                path,
                running: false,
            })
        })
        .collect()
}

/// `file:///Applications/Visual%20Studio%20Code.app/` → `/Applications/Visual Studio Code.app`。
fn file_url_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = rest.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8(out).ok()?;
    Some(path.trim_end_matches('/').to_string())
}

fn stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// 用户写的一项 → App：.app 路径（可用 `~`）、bundle id（`com.apple.Safari`）或 App 名（中英文都行）。
fn resolve(name: &str, running: &[AppEntry]) -> Option<AppEntry> {
    let entry = |path: String, name: String| AppEntry {
        name,
        path,
        running: false,
    };
    if name.starts_with('/') || name.starts_with("~/") {
        let path = match name.strip_prefix("~/") {
            Some(rest) => crate::paths::home_dir().ok()?.join(rest),
            None => PathBuf::from(name),
        };
        let path = path.to_string_lossy().trim_end_matches('/').to_string();
        return Path::new(&path).exists().then(|| entry(path.clone(), stem(&path)));
    }
    let looks_like_bundle_id = name.contains('.')
        && !name.contains(char::is_whitespace)
        && !name.to_ascii_lowercase().ends_with(".app");
    if looks_like_bundle_id {
        let url = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(name));
        if let Some(path) = url.and_then(|url| url.path()) {
            let path = path.to_string();
            return Some(entry(path.clone(), stem(&path)));
        }
    }
    let bare = name.strip_suffix(".app").unwrap_or(name);
    if let Some(app) = running.iter().find(|app| app.name.eq_ignore_ascii_case(bare)) {
        return Some(app.clone());
    }
    if let Some((path, title)) = crate::providers::apps::find_by_name(bare) {
        return Some(entry(path, title));
    }
    // 索引还没建好（刚启动）时退回常见目录。
    let dirs = [
        "/Applications",
        "/System/Applications",
        "/System/Applications/Utilities",
        "/Applications/Utilities",
    ];
    dirs.iter()
        .map(|dir| Path::new(dir).join(format!("{bare}.app")))
        .find(|path| path.exists())
        .map(|path| {
            let path = path.to_string_lossy().into_owned();
            entry(path, bare.to_string())
        })
}

/// 切到这个 App：没运行就打开，运行着就激活（没有窗口时像点程序坞图标一样让它开一个窗口）。
pub fn open(app: &AppEntry) -> anyhow::Result<()> {
    if crate::effects::dry("open", &app.path).is_some() {
        return Ok(());
    }
    let status = std::process::Command::new("/usr/bin/open")
        .arg(&app.path)
        .status()?;
    anyhow::ensure!(status.success(), "open exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn reads_pinned_dock_apps_in_order() {
        // 程序坞模式的编号跟着程序坞的顺序走；已经删掉的 App（路径不存在）不占编号。
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>persistent-apps</key><array>
<dict><key>tile-data</key><dict><key>file-label</key><string>Safari</string>
<key>file-data</key><dict><key>_CFURLString</key><string>file:///Applications/Safari.app/</string></dict></dict></dict>
<dict><key>tile-data</key><dict><key>file-label</key><string>Gone</string>
<key>file-data</key><dict><key>_CFURLString</key><string>file:///Applications/Nope%20Not%20Here.app/</string></dict></dict></dict>
<dict><key>tile-data</key><dict><key>file-data</key><dict><key>_CFURLString</key><string>file:///System/Applications/Notes.app/</string></dict></dict></dict>
</array></dict></plist>"#;
        let value = plist::Value::from_reader_xml(xml.as_bytes()).unwrap();
        let apps = dock_apps(&value);
        let names: Vec<_> = apps.iter().map(|a| (a.name.as_str(), a.path.as_str())).collect();
        let mut want = vec![];
        if Path::new("/Applications/Safari.app").exists() {
            want.push(("Safari", "/Applications/Safari.app"));
        }
        if Path::new("/System/Applications/Notes.app").exists() {
            want.push(("Notes", "/System/Applications/Notes.app"));
        }
        assert_eq!(names, want);
    }

    #[test]
    fn decodes_file_urls() {
        assert_eq!(
            file_url_path("file:///Applications/Visual%20Studio%20Code.app/").as_deref(),
            Some("/Applications/Visual Studio Code.app")
        );
        assert_eq!(
            file_url_path("file:///Applications/%E5%BE%AE%E4%BF%A1.app/").as_deref(),
            Some("/Applications/微信.app")
        );
        assert_eq!(file_url_path("https://example.com"), None);
    }

    #[test]
    fn resolves_paths_and_names() {
        // 写 .app 路径、带不带 .app 的名字都能找到；找不到的返回 None（调用方会报出来）。
        if Path::new("/System/Applications/Calculator.app").exists() {
            let by_path = resolve("/System/Applications/Calculator.app/", &[]).unwrap();
            assert_eq!(by_path.path, "/System/Applications/Calculator.app");
            let by_name = resolve("Calculator.app", &[]).unwrap();
            assert_eq!(by_name.path, "/System/Applications/Calculator.app");
        }
        let running = [AppEntry {
            name: "微信".into(),
            path: "/Applications/WeChat.app".into(),
            running: true,
        }];
        assert_eq!(resolve("微信", &running).unwrap().path, "/Applications/WeChat.app");
        assert!(resolve("Definitely Not An App 12345", &[]).is_none());
    }
}
