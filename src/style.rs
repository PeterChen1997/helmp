//! 设计稿配色（macOS Tahoe 原生，见 design/canvas 的视觉规范便签）。浅色、深色两套，
//! 按窗口外观和「设置 › 外观」选择；插件主题生效时换成主题的配色（`themed`）。
//! 启动器面板、设置窗口、引导窗口共用。

use gpui_kit::*;

use crate::config::Appearance;
use crate::providers::plugins::theme::{Colors, Rgb};
use crate::provider::{Tint, Tone};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// 面板毛玻璃底色（半透明，窗口本身是 Blurred）。
    pub panel: Hsla,
    /// 设置窗口内容区底色。
    pub window: Hsla,
    /// 设置侧栏。
    pub sidebar: Hsla,
    /// 分组表单底色。
    pub group: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub separator: Hsla,
    pub selection: Hsla,
    pub selection_fg: Hsla,
    pub selection_muted: Hsla,
    pub key_bg: Hsla,
    pub key_fg: Hsla,
    pub card: Hsla,
    pub control: Hsla,
    pub accent: Hsla,
    /// 强调色底上的文字（主按钮、角标）。
    pub accent_fg: Hsla,
    pub danger: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgba(hex).into()
}

pub fn light() -> Palette {
    Palette {
        dark: false,
        panel: c(0xf6f6f8bd),
        window: c(0xfcfcfdf0),
        sidebar: c(0xececf0b3),
        group: c(0x00000009),
        fg: c(0x1d1d1fff),
        muted: c(0x6e6e73ff),
        separator: c(0x00000014),
        selection: c(0x0b63e5ff),
        selection_fg: c(0xffffffff),
        selection_muted: c(0xffffffe0),
        key_bg: c(0x00000012),
        key_fg: c(0x3a3a3cff),
        card: c(0xffffff99),
        control: c(0xffffffff),
        accent: c(0x0b63e5ff),
        accent_fg: c(0xffffffff),
        danger: c(0xb3261eff),
    }
}

pub fn dark() -> Palette {
    Palette {
        dark: true,
        panel: c(0x262629c7),
        window: c(0x1e1e20f2),
        sidebar: c(0x2c2c30b3),
        group: c(0xffffff0d),
        fg: c(0xf5f5f7ff),
        muted: c(0xa1a1a6ff),
        separator: c(0xffffff1a),
        selection: c(0x0a5fd6ff),
        selection_fg: c(0xffffffff),
        selection_muted: c(0xffffffd9),
        key_bg: c(0xffffff1f),
        key_fg: c(0xe5e5eaff),
        card: c(0xffffff12),
        control: c(0x3a3a3eff),
        accent: c(0x3b8bffff),
        accent_fg: c(0xffffffff),
        danger: c(0xff6b5eff),
    }
}

/// 压在画面上的深色提示条的黑底不透明度（截图的尺寸标签、操作提示、「已复制」、钉图缩放百分比）。
/// 以前各处 0.66 / 0.72 / 0.78 各写各的。
pub const SCRIM_HINT: f32 = 0.78;
/// 带按钮的提示条要更实一些，按钮才看得清。
pub const SCRIM_ACTIONS: f32 = 0.88;
/// 设置窗口里次级列表（模型、扩展、插件、忽略的应用）选中 / 展开那一行的底色：主色乘这个不透明度。
/// 以前 0.08 / 0.10 / 0.12 三种。
pub const SELECTION_TINT: f32 = 0.12;
/// 录屏、停止按钮的红色：压在用户画面上，不随浅 / 深色变。
pub const RECORDING_RED: u32 = 0xFF3B30;

/// 当前应使用的配色：设置里强制浅 / 深色优先，否则跟随窗口外观。
pub fn palette(window: &Window) -> Palette {
    let mut pal = match crate::config::get().appearance {
        Appearance::Light => light(),
        Appearance::Dark => dark(),
        Appearance::System => match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => dark(),
            _ => light(),
        },
    };
    // 插件主题只换配色，浅 / 深仍按上面的设置（见 providers::plugins::theme）。
    if let Some(active) = crate::providers::plugins::theme::current() {
        pal = themed(pal, active.theme.colors(pal.dark));
    }
    // 液态玻璃自己就保证了文字可读；面板再铺七成多的底色会把折射和高光盖住，调淡一些。
    if crate::panel::liquid_glass_available() {
        pal.panel.a = if pal.dark { 0x99 as f32 / 255. } else { 0x80 as f32 / 255. };
    }
    pal
}

/// 把插件主题的配色套到浅 / 深色上：清单只给四个令牌，半透明度沿用默认配色，其余颜色由令牌推导；
/// 中性的叠色（分隔线、按键底、卡片）保持不变。
pub fn themed(mut pal: Palette, colors: &Colors) -> Palette {
    let with_alpha = |rgb: Rgb, alpha: u32| c(rgb.hex() << 8 | alpha);
    let opaque = |rgb: Rgb| with_alpha(rgb, 0xff);
    let (bg, fg) = (colors.background, colors.foreground);
    pal.panel = with_alpha(bg, if pal.dark { 0xc7 } else { 0xbd });
    pal.window = with_alpha(bg, if pal.dark { 0xf2 } else { 0xf0 });
    pal.sidebar = with_alpha(bg.mix(fg, 0.06), 0xb3);
    pal.fg = opaque(fg);
    pal.muted = opaque(colors.muted);
    pal.key_fg = opaque(fg.mix(bg, 0.2));
    pal.selection = opaque(colors.selection);
    pal.selection_fg = opaque(colors.selection_fg);
    pal.selection_muted = with_alpha(colors.selection_fg, if pal.dark { 0xd9 } else { 0xe0 });
    pal.accent = opaque(colors.accent);
    pal.accent_fg = opaque(colors.accent_fg);
    pal
}

/// 图标底块颜色。
pub fn tint(tint: Tint) -> Hsla {
    c(match tint {
        Tint::Blue => 0x0b63e5ff,
        Tint::Indigo => 0x5e5ce6ff,
        Tint::Purple => 0x8944abff,
        Tint::Orange => 0xe8790aff,
        Tint::Teal => 0x0a7f8aff,
        Tint::Green => 0x1f8a3bff,
        Tint::Red => 0xd93a2fff,
        Tint::Gray => 0x8e8e93ff,
        Tint::Graphite => 0x3a3a3cff,
    })
}

/// 范围标签（搜索栏左侧）的底色与文字色。
pub fn scope_colors(tint: Tint, dark: bool) -> (Hsla, Hsla) {
    let base = self::tint(tint);
    let bg = base.opacity(if dark { 0.3 } else { 0.14 });
    let fg = if dark {
        base.blend(c(0xffffffb3))
    } else {
        base.blend(c(0x0000004d))
    };
    (bg, fg)
}

/// 状态标签的底色与文字色。
pub fn tone_colors(tone: Tone, dark: bool) -> (Hsla, Hsla) {
    let (bg, fg) = match (tone, dark) {
        (Tone::Waiting, false) => (0xffe7c7ff, 0x8a3b00ff),
        (Tone::Running, false) => (0xdceaffff, 0x0a4fb8ff),
        (Tone::Done, false) => (0xdcf2e1ff, 0x1c6b30ff),
        (Tone::Accent, false) => (0x0b63e51f, 0x0a4fb8ff),
        (Tone::Neutral, false) => (0x0000000f, 0x48484aff),
        (Tone::Waiting, true) => (0x8a3b0059, 0xffc58aff),
        (Tone::Running, true) => (0x0a4fb859, 0x9cc4ffff),
        (Tone::Done, true) => (0x1c6b3059, 0x9be0abff),
        (Tone::Accent, true) => (0x3b8bff33, 0x9cc4ffff),
        (Tone::Neutral, true) => (0xffffff1a, 0xd1d1d6ff),
    };
    (c(bg), c(fg))
}
