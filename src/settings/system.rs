//! 设置窗口用到的系统接口：登录项（SMAppService）、按 bundle id 找 App、目录统计。

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use crate::i18n::tr;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// 当前进程是否从 `.app` 包里运行。从 `target/` 直接跑的二进制没有包，注册不了登录项。
pub fn running_from_bundle() -> bool {
    NSBundle::mainBundle()
        .bundlePath()
        .to_string()
        .ends_with(".app")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItemStatus {
    Enabled,
    NotRegistered,
    /// 已注册但被用户在「系统设置 › 登录项」里关掉，需要用户手动允许。
    RequiresApproval,
    NotFound,
}

/// 查询登录项状态。注意它不是只读的：系统按 bundle id 记登录项，谁来查，就把登记的路径改成谁的 `.app`。
/// 开发包查一次，「开机时自动启动」就指到 target/ 里去了，那份删掉后开机什么都不会启动。
/// 所以没有用户操作时要走 [`installed_login_item_status`]。
fn login_item_status() -> LoginItemStatus {
    // SAFETY: 只读查询，主 App 服务对象由系统管理。
    let status = unsafe { SMAppService::mainAppService().status() };
    match status {
        SMAppServiceStatus::Enabled => LoginItemStatus::Enabled,
        SMAppServiceStatus::RequiresApproval => LoginItemStatus::RequiresApproval,
        SMAppServiceStatus::NotRegistered => LoginItemStatus::NotRegistered,
        _ => LoginItemStatus::NotFound,
    }
}

/// 登录项状态，只有装在「应用程序」里、正常运行的 Helmp 才查；开发包、临时副本、自检和隔离运行返回 None。
pub fn installed_login_item_status() -> Option<LoginItemStatus> {
    let bundle = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
    let home = crate::paths::home_dir().ok();
    owns_login_item(&bundle, home.as_deref(), isolated_run()).then(login_item_status)
}

fn owns_login_item(bundle: &Path, home: Option<&Path>, isolated: bool) -> bool {
    !isolated
        && bundle.extension().is_some_and(|ext| ext == "app")
        && (bundle.starts_with("/Applications")
            || home.is_some_and(|home| bundle.starts_with(home.join("Applications"))))
}

/// 图形自检、演练，或者换了数据目录：在测试，不是用户在用。
fn isolated_run() -> bool {
    crate::effects::dry_run()
        || std::env::vars_os().any(|(name, _)| {
            let name = name.to_string_lossy();
            name.starts_with("HELMP_SELF_TEST") || name == "HELMP_DATA_DIR"
        })
}

/// 启动时查一次登录项，让系统把登记的路径改回这一份：别的副本可能已经把它指走了。
/// 开关开着、系统那边却没启用时上报（用户可能在系统设置里关了，不替用户重新打开）。
pub fn refresh_login_item(cx: &gpui_kit::App) {
    if !crate::config::get().general.launch_at_login {
        return;
    }
    // 要和系统服务来回几十毫秒，不占主线程。
    cx.background_executor()
        .spawn(async {
            if let Some(status) = installed_login_item_status()
                && status != LoginItemStatus::Enabled
            {
                eprintln!("helmp: 开机自动启动已打开，但系统登录项状态是 {status:?}");
                crate::telemetry::login_item_inactive(match status {
                    LoginItemStatus::RequiresApproval => "requires_approval",
                    LoginItemStatus::NotRegistered => "not_registered",
                    LoginItemStatus::Enabled | LoginItemStatus::NotFound => "not_found",
                });
            }
        })
        .detach();
}

/// 注册 / 注销「开机时自动启动」。失败时返回给界面显示的原因。
pub fn set_launch_at_login(enabled: bool) -> Result<()> {
    if isolated_run() {
        bail!(
            "{}",
            tr(
                "自检、演练或换了数据目录时不改系统登录项",
                "Login items aren't changed during self-tests, dry runs or with a custom data folder."
            )
        );
    }
    if !running_from_bundle() {
        bail!(
            "{}",
            tr(
                "当前不是从 Helmp.app 运行（例如直接运行 target/ 里的二进制），系统不允许注册登录项",
                "Helmp isn't running from Helmp.app (for example, a binary in target/), so macOS won't add it as a login item."
            )
        );
    }
    // SAFETY: SMAppService 的标准用法，在主线程调用。
    let result = unsafe {
        let service = SMAppService::mainAppService();
        if enabled {
            service.registerAndReturnError()
        } else {
            service.unregisterAndReturnError()
        }
    };
    result.map_err(|err| anyhow!("{}", err.localizedDescription()))?;
    if enabled && login_item_status() == LoginItemStatus::RequiresApproval {
        bail!(
            "{}",
            tr(
                "已注册，但需要在「系统设置 › 通用 › 登录项」中允许 Helmp",
                "Registered, but Helmp needs to be allowed in System Settings › General › Login Items."
            )
        );
    }
    Ok(())
}

pub fn open_login_items_settings() {
    // SAFETY: 打开系统设置的登录项面板，无参数。
    unsafe { SMAppService::openSystemSettingsLoginItems() };
}

/// 按 bundle id 找到已安装的 App 路径（用于显示名字和图标）。
pub fn app_path_for_bundle_id(bundle_id: &str) -> Option<PathBuf> {
    let url = NSWorkspace::sharedWorkspace()
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
    url.path().map(|path| PathBuf::from(path.to_string()))
}

/// 目录里的脚本文件数（不含隐藏文件和子目录）。目录不存在时返回 None。
pub fn count_scripts(dir: &Path) -> Option<usize> {
    let entries = std::fs::read_dir(dir).ok()?;
    Some(
        entries
            .flatten()
            .filter(|entry| {
                !entry.file_name().to_string_lossy().starts_with('.')
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
            })
            .count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_binary_is_not_a_bundle() {
        // 从 target/ 运行时必须识别出来，界面才能说明登录项为什么开不了，而不是静默失败。
        assert!(!running_from_bundle());
        assert!(set_launch_at_login(true).is_err());
    }

    #[test]
    fn only_the_installed_app_touches_the_login_item() {
        // 查询登录项会把系统登记的路径改成查询者自己。12-15 用开发包开过设置窗口，登记指到了 target/，
        // 那份删掉后用户每次开机 Helmp 都不启动。所以开发包、临时副本和隔离运行都不能查。
        let home = Some(Path::new("/Users/me"));
        let owns = |path: &str, isolated| owns_login_item(Path::new(path), home, isolated);
        assert!(owns("/Applications/Helmp.app", false));
        assert!(owns("/Users/me/Applications/Helmp.app", false));
        for path in [
            "/Users/me/code/helep/target/release/Helmp.app",
            "/Users/me/Downloads/Helmp.app",
            "/ApplicationsEvil/Helmp.app",
            "/Applications/helmp",
        ] {
            assert!(!owns(path, false), "{path}");
        }
        assert!(!owns("/Applications/Helmp.app", true), "用正式版跑自检也不能动");
    }

    #[test]
    fn finds_system_apps_by_bundle_id() {
        let path = app_path_for_bundle_id("com.apple.calculator").unwrap();
        assert!(path.to_string_lossy().ends_with("Calculator.app"));
        assert_eq!(app_path_for_bundle_id("dev.helmp.does-not-exist"), None);
    }

    #[test]
    fn counts_only_visible_files() {
        let dir = std::env::temp_dir().join(format!("helmp-settings-count-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.sh"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        assert_eq!(count_scripts(&dir), Some(1));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(count_scripts(&dir), None);
    }
}
