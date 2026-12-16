//! Provider 注册表。新增模块：在这里加 `mod xxx;`，并在 `all()` 里加一行。

pub mod agents;
pub mod apps;
mod bookmarks;
mod builtin;
mod calculator;
mod processes;
pub mod clipboard;
mod dictionary;
pub(crate) mod files;
pub(crate) mod notes;
pub mod plugins;
pub mod mcp;
mod color;
mod devtools;
mod emoji;
pub(crate) mod screenshot;
mod scripts;
mod settings_panes;
pub mod snippets;
mod system;
mod toggles;
mod time;
mod translate;
mod window;
pub mod websearch;

use std::sync::Arc;

/// 查询末尾「 !」= 跳过确认页。深链接要把它从外来的查询里去掉，见 `crate::deeplink::parse`。
pub(crate) use scripts::args::strip_confirmation;

use crate::provider::Provider;

pub fn all() -> Vec<Arc<dyn Provider>> {
    vec![
        Arc::new(builtin::Builtin),
        Arc::new(calculator::Calculator),
        Arc::new(system::System::new()),
        Arc::new(apps::Apps::default()),
        Arc::new(screenshot::Screenshot),
        Arc::new(clipboard::Clipboard::new()),
        Arc::new(scripts::Scripts::new()),
        Arc::new(plugins::Plugins::new()),
        Arc::new(mcp::Mcp),
        Arc::new(agents::Agents::default()),
        Arc::new(translate::Translate::default()),
        Arc::new(processes::Processes::default()),
        Arc::new(window::Window),
        Arc::new(snippets::Snippets::default()),
        Arc::new(notes::Notes::default()),
        Arc::new(websearch::WebSearch::new()),
        Arc::new(files::Files::new()),
        Arc::new(settings_panes::SettingsPanes),
        Arc::new(toggles::Toggles::new()),
        Arc::new(bookmarks::Bookmarks::default()),
        Arc::new(dictionary::Dictionary::new()),
        Arc::new(time::Time),
        Arc::new(devtools::DevTools),
        Arc::new(emoji::Emoji),
        Arc::new(color::Color),
    ]
}

/// 公历日期 → 1970-01-01 起的天数（Howard Hinnant 的算法）。Spotlight 的日期和片段的 `{date}` 都用它。
pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates_count_days_from_the_unix_epoch() {
        // 文件的「上次使用」排序和片段里的日期都从这个天数算起，差一天就是错的日期。
        assert_eq!(super::days_from_civil(1970, 1, 1), 0);
        assert_eq!(super::days_from_civil(2026, 11, 10), 20_767);
        assert_eq!(super::days_from_civil(2024, 2, 29) + 1, super::days_from_civil(2024, 3, 1));
    }
}
