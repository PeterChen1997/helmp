//! 面板窗口的平台适配层。
//!
//! - 显示 / 隐藏：面板是 GPUI 的 `WindowKind::PopUp`（NSPanel），但创建后去掉了 NonactivatingPanel
//!   （见 [`make_activating`]）：唤起时激活 Helmp，中文等输入法才能组字；收起时把前台还给唤起前的 App
//!   （[`restore_previous_app`]），粘贴类动作发 ⌘V 前会等焦点回去。回归检查：script/ime-check.sh。
//! - 毛玻璃：GPUI 的 Blurred 背景做不出圆角，这里在 GPUI 的视图下面垫一层
//!   `NSVisualEffectView`（材质 popover，跟随系统明暗），用圆角遮罩图裁成设计稿的 26 pt 圆角，
//!   窗口本身透明、阴影跟随遮罩形状。GPUI 只画半透明的内容层。
//! - 定位：每次显示前按 `config.general.panel_screen` 选屏（鼠标所在屏或主屏），
//!   水平居中、顶边落在可见区域自上而下 1/4 处（类 Spotlight）。坐标换算是纯函数，见测试。
//! - 尺寸：根搜索有结果时向下长高，进出功能页时调整宽度。顶边和水平中心不动，
//!   见 [`frame_keeping_top_center`] / [`set_size`]；毛玻璃视图随窗口自动拉伸。

use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use gpui_kit::*;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSEvent, NSImage, NSScreen, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize};

use crate::config::PanelScreen;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// 面板圆角：只有搜索栏时 52 高、圆角 26，正好是胶囊。
pub const CORNER_RADIUS: f64 = 26.0;

/// 把面板窗口改成圆角毛玻璃。在窗口创建后调用一次。
pub fn install_glass(window: &Window) {
    let (Some(ns_window), Some(mtm)) = (ns_window(window), MainThreadMarker::new()) else {
        eprintln!("helmp: 无法取得 NSWindow，面板不使用毛玻璃");
        return;
    };
    let Some(content) = ns_window.contentView() else {
        eprintln!("helmp: 面板没有 contentView，不使用毛玻璃");
        return;
    };

    let fill =
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    if liquid_glass_available() {
        // macOS 26 起用系统的液态玻璃（NSGlassEffectView）：折射、高光随背景变化，圆角由它自己裁。
        let glass = objc2_app_kit::NSGlassEffectView::initWithFrame(
            objc2_app_kit::NSGlassEffectView::alloc(mtm),
            content.frame(),
        );
        glass.setStyle(objc2_app_kit::NSGlassEffectViewStyle::Regular);
        glass.setCornerRadius(CORNER_RADIUS);
        glass.setAutoresizingMask(fill);
        ns_window.setContentView(Some(&glass));
        content.setFrame(glass.bounds());
        content.setAutoresizingMask(fill);
        glass.setContentView(Some(&content));
        clip_to_corners(&glass);
        crate::trace::log("面板使用液态玻璃（NSGlassEffectView）");
    } else {
        let effect =
            NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), content.frame());
        effect.setMaterial(NSVisualEffectMaterial::Popover);
        effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect.setState(NSVisualEffectState::Active);
        effect.setMaskImage(Some(&rounded_mask(CORNER_RADIUS)));
        effect.setAutoresizingMask(fill);
        // GPUI 的视图挪到毛玻璃视图里面，仍然铺满窗口。
        ns_window.setContentView(Some(&effect));
        content.setFrame(effect.bounds());
        content.setAutoresizingMask(fill);
        effect.addSubview(&content);
    }
    // GPUI 画画面的视图是 contentView 的子视图（gpui 把它 addSubview 进去），图层在它身上。
    match find_gpui_view(&content) {
        Some(gpui_view) => pin_contents_to_top(&gpui_view),
        None => eprintln!("helmp: 面板里找不到 GPUI 视图，改尺寸时可能闪动"),
    }
    ensure_text_input(&ns_window);

    ns_window.setOpaque(false);
    ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
    ns_window.setHasShadow(true);
    ns_window.invalidateShadow();
}

/// 液态玻璃在 cornerRadius 之外还会画一圈矩形的边缘，窗口阴影按它算成直角，
/// 从面板下面两个透明的圆角里露出来（阴影往下偏，底部最明显）。把玻璃的图层按同一圆角裁掉，
/// 阴影就跟着圆角走。
fn clip_to_corners(view: &NSView) {
    view.setWantsLayer(true);
    // SAFETY: NSView 的 layer 返回图层或 nil；setWantsLayer 之后玻璃视图一定有 CALayer。
    let layer: Option<Retained<objc2::runtime::AnyObject>> = unsafe { objc2::msg_send![view, layer] };
    let Some(layer) = layer else {
        eprintln!("helmp: 玻璃视图没有图层，面板底角的阴影可能是直角");
        return;
    };
    // SAFETY: cornerRadius（CGFloat）与 masksToBounds（BOOL）都是 CALayer 的属性。
    unsafe {
        let _: () = objc2::msg_send![&*layer, setCornerRadius: CORNER_RADIUS];
        let _: () = objc2::msg_send![&*layer, setMasksToBounds: true];
    }
}

/// 改窗口尺寸后 GPUI 要到下一帧才按新尺寸重画，这之间系统会先显示上一帧；Metal 图层默认把它
/// 拉伸到新尺寸，搜索栏的字和图标会被拉长再弹回（打字长高、删空收回时「跳一下」）。
/// 改成贴顶不缩放：那一帧旧画面原样留在顶部，新露出的部分先是毛玻璃，搜索栏纹丝不动。
fn pin_contents_to_top(view: &NSView) {
    // SAFETY: NSView 的 layer 返回图层或 nil；GPUI 的视图由 makeBackingLayer 提供 CAMetalLayer。
    let layer: Option<Retained<objc2::runtime::AnyObject>> = unsafe { objc2::msg_send![view, layer] };
    let Some(layer) = layer else {
        eprintln!("helmp: 面板视图没有图层，改尺寸时可能闪动");
        return;
    };
    // kCAGravityTop 的值就是 "top"：水平居中、贴顶边（macOS 上图层不翻转，top 即视觉上沿）。
    let top = objc2_foundation::NSString::from_str("top");
    // SAFETY: CALayer 的 contentsGravity 是 NSString 属性。
    unsafe { objc2::msg_send![&*layer, setContentsGravity: &*top] }
    crate::trace::log("面板内容图层改为贴顶不拉伸");
}

/// 系统有没有液态玻璃（macOS 26+ 的 NSGlassEffectView）。环境变量 HELMP_NO_LIQUID_GLASS 可强制退回旧毛玻璃。
pub fn liquid_glass_available() -> bool {
    std::env::var_os("HELMP_NO_LIQUID_GLASS").is_none()
        && objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

/// 可拉伸的圆角遮罩：四角按 radius 保留，中间拉伸。
fn rounded_mask(radius: f64) -> Retained<NSImage> {
    let edge = radius * 2.0 + 1.0;
    let handler = RcBlock::new(move |rect: NSRect| -> Bool {
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
        NSColor::blackColor().set();
        path.fill();
        Bool::YES
    });
    let image =
        NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(edge, edge), false, &handler);
    image.setCapInsets(NSEdgeInsets {
        top: radius,
        left: radius,
        bottom: radius,
        right: radius,
    });
    image
}

/// 先用非激活方式让面板成为 key window；系统不允许时（后台 App 在没有用户输入事件时
/// 被较新的 macOS 拒绝成为 key）退回到激活整个 App，保证键盘一定能输入。
pub fn show(window: &mut Window, cx: &mut App) {
    let Some(ns_window) = ns_window(window) else {
        eprintln!("helmp: 无法取得 NSWindow，退回 GPUI 激活");
        cx.activate(true);
        window.activate_window();
        return;
    };
    crate::trace::log(format!("panel.show 前：is_key={}", ns_window.isKeyWindow()));
    if let Some(view) = ns_window.contentView() {
        // 隐藏期间 GPUI 不重绘，显示前标脏，避免闪出上一帧。
        view.setNeedsDisplay(true);
    }
    position(&ns_window);
    ensure_text_input(&ns_window);
    // HELMP_SELF_TEST_KEY_WINDOW：自检里需要面板真的成为 key window（测真实按键与输入法）时才设，
    // 会短暂抢焦点；平时自检仍放在屏幕外、不抢键盘。
    if offscreen_self_test() {
        // 图形自检不能抢用户的键盘：摆在屏幕外，也不成为 key window（按键由自检直接注入）。
        ns_window.setFrameOrigin(objc2_foundation::NSPoint::new(-10000.0, -10000.0));
        ns_window.orderFrontRegardless();
        crate::trace::log(format!("panel.show 自检：{}", input_context_state(&ns_window)));
        return;
    }
    remember_previous_app();
    // 先激活 Helmp 再让面板成为 key：输入法只给激活的 App 建立组字会话（见 make_activating）。
    cx.activate(true);
    ns_window.makeKeyAndOrderFront(None);
    crate::trace::log(format!(
        "panel.show 非激活方式后：is_key={} {}",
        ns_window.isKeyWindow(),
        input_context_state(&ns_window)
    ));
    if ns_window.isKeyWindow() {
        return;
    }
    if !FALLBACK_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("helmp: 面板未能以非激活方式成为 key window，改为激活 App");
    }
    cx.activate(true);
    ns_window.makeKeyAndOrderFront(None);
    crate::trace::log(format!(
        "panel.show 激活 App 后：is_key={}",
        ns_window.isKeyWindow()
    ));
}

/// 唤起后多久核对面板有没有真的拿到键盘。激活是异步的：`activate` 刚返回时 App 还没激活，
/// 正常情况下几十毫秒内就成为 key（自检的 show-latency）。
pub const FOCUS_CHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// 唤起后的焦点核对结果，见 [`verify_focus`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusCheck {
    /// 面板已经拿到键盘。
    Ok,
    /// 系统没让 Helmp 到前台，已退回非激活面板，键盘回到了面板。
    Recovered,
    /// 退回之后面板仍不是 key window。
    Lost,
    /// 退回之后仍不是 key，但前台是锁屏 / 登录窗口或系统授权框（见 [`system_owns_keyboard`]）：
    /// 键盘被系统占着，任何 App 都拿不到，属预期，不是 Helmp 的缺陷（CARM-1052）。
    SystemFront,
}

/// 前台是这些系统进程时，键盘归系统，面板拿不到 key 是预期的（CARM-1052）：
/// 锁屏 / 登录窗口 / 快速切换用户由 loginwindow 画，管理员授权框由 SecurityAgent 画。
pub fn system_owns_keyboard(frontmost: &str) -> bool {
    matches!(frontmost, "com.apple.loginwindow" | "com.apple.SecurityAgent")
}

fn frontmost_bundle_id() -> String {
    objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string())
        .unwrap_or_default()
}

/// 键盘按键此刻会不会进面板：面板必须是 key window，并且要么是非激活面板（不需要激活也收键盘），
/// 要么 Helmp 已激活、且系统当前的输入上下文就是面板输入框的（`input_current`）。
/// 面板是 key、但 App 没激活时，按键进的是前台那个 App；App 激活了、输入上下文却不是面板的，
/// 字同样插不进输入框。
pub fn receives_keys(key: bool, app_active: bool, nonactivating: bool, input_current: bool) -> bool {
    key && (nonactivating || (app_active && input_current))
}

/// 面板此刻有没有键盘，见 [`receives_keys`]。
pub fn has_keyboard(window: &Window) -> bool {
    ns_window(window).is_some_and(|ns_window| {
        receives_keys(
            ns_window.isKeyWindow(),
            app_is_active(),
            is_nonactivating(&ns_window),
            input_context_current(&ns_window),
        )
    })
}

/// 系统当前的文字输入上下文是不是面板第一响应者（GPUIView）的。
fn input_context_current(ns_window: &NSWindow) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let ours = ns_window
        .firstResponder()
        .and_then(|r| r.downcast::<objc2_app_kit::NSView>().ok())
        .and_then(|view| view.inputContext());
    match (ours, objc2_app_kit::NSTextInputContext::currentInputContext(mtm)) {
        (Some(ours), Some(current)) => std::ptr::eq(Retained::as_ptr(&ours), Retained::as_ptr(&current)),
        _ => false,
    }
}

fn app_is_active() -> bool {
    MainThreadMarker::new()
        .is_some_and(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isActive())
}

fn is_nonactivating(ns_window: &NSWindow) -> bool {
    ns_window
        .styleMask()
        .contains(objc2_app_kit::NSWindowStyleMask::NonactivatingPanel)
}

/// 诊断：面板是不是 key、Helmp 激活没有、是不是退回了非激活面板、前台是哪个 App（bundle id，不含任何内容）。
pub fn focus_state(window: &Window) -> String {
    let Some(ns_window) = ns_window(window) else {
        return "no-ns-window".into();
    };
    let front = frontmost_bundle_id();
    format!(
        "key={} app_active={} nonactivating={} input_current={} frontmost={front}",
        ns_window.isKeyWindow(),
        app_is_active(),
        is_nonactivating(&ns_window),
        input_context_current(&ns_window)
    )
}

/// 唤起 [`FOCUS_CHECK_DELAY`] 之后核对面板有没有真的拿到键盘，没有就退回非激活面板（CARM-340）。
///
/// 面板唤起时要激活 Helmp（输入法只给激活的 App 组字，见 [`make_activating`]），但激活可能被系统拒绝：
/// macOS 27 的 WindowServer 只让「用户刚操作过」的 App 到前台，否则记一条
/// `CPS: Denying Helmp the right to be in front because it is not in the list of permittedFrontASNs`。
/// 被拒时 `makeKeyAndOrderFront` 照样把面板摆上屏幕，但 Helmp 没激活、面板也不是 key：
/// 用户看得到面板，打的字却进不去（进了原来的 App）；下次唤起被放行时又正常，所以是偶发。
/// 这时给面板加回 NonactivatingPanel 再 makeKey：
/// 非激活面板不需要 App 到前台也能成为 key window（Spotlight 式），键盘回到面板。
/// 收起时 [`hide`] 去掉这个样式，下次唤起照常先激活 App。窗口和 App 都对、只是系统输入上下文
/// 不是面板的，就重新设一次第一响应者。两种情况都会经调用方记 `panel.not_key`：自愈的只留 breadcrumb，
/// 仍拿不到键盘的才报 Sentry error；前台是锁屏 / 授权框时（[`FocusCheck::SystemFront`]）也只留 breadcrumb。
pub fn verify_focus(window: &Window) -> FocusCheck {
    let Some(ns_window) = ns_window(window) else {
        return FocusCheck::Lost;
    };
    if offscreen_self_test() || !ns_window.isVisible() || has_keyboard(window) {
        return FocusCheck::Ok;
    }
    crate::trace::log(format!("面板唤起后没拿到键盘：{}", focus_state(window)));
    if ns_window.isKeyWindow() && app_is_active() {
        // 窗口和 App 都对，只是输入上下文没跟上：重新设一次第一响应者，让 AppKit 重新激活输入上下文。
        ns_window.makeFirstResponder(None);
        ensure_text_input(&ns_window);
    } else {
        ns_window.setStyleMask(ns_window.styleMask() | objc2_app_kit::NSWindowStyleMask::NonactivatingPanel);
        ns_window.makeKeyAndOrderFront(None);
        ensure_text_input(&ns_window);
    }
    if has_keyboard(window) {
        FocusCheck::Recovered
    } else if system_owns_keyboard(&frontmost_bundle_id()) {
        FocusCheck::SystemFront
    } else {
        FocusCheck::Lost
    }
}

/// 退回非激活面板之后多久再看一次 Helmp 有没有被激活（见 [`restore_activating_if_active`]）。
pub const LATE_ACTIVATION_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

/// [`verify_focus`] 退回非激活面板后，激活请求若只是来得慢（不是被 WindowServer 拒绝），Helmp 稍后仍会被激活。
/// 这时把面板改回激活型并重新 makeKey：非激活面板上输入法组不了字（见 [`make_activating`]），
/// 不必等到下次唤起才恢复。返回是否改回了。
pub fn restore_activating_if_active(window: &Window) -> bool {
    let Some(ns_window) = ns_window(window) else {
        return false;
    };
    if !ns_window.isVisible() || !is_nonactivating(&ns_window) || !app_is_active() {
        return false;
    }
    ns_window.setStyleMask(panel_style_mask(ns_window.styleMask()));
    ns_window.makeKeyAndOrderFront(None);
    ensure_text_input(&ns_window);
    crate::trace::log(format!("Helmp 晚到的激活生效，面板改回激活型：{}", focus_state(window)));
    true
}

/// 图形自检默认把面板摆在屏幕外、不抢键盘（见 [`show`]）。
fn offscreen_self_test() -> bool {
    std::env::var_os("HELMP_SELF_TEST").is_some()
        && std::env::var_os("HELMP_SELF_TEST_KEY_WINDOW").is_none()
}

/// GPUI 的窗口内容视图是一层普通 NSView 容器，真正接收文字输入的 `GPUIView` 在它里面。
/// 第一响应者若停在容器上，按键仍会被窗口转发给 GPUI，但 AppKit 不给容器建输入上下文，
/// ABC 等键盘布局下字插不进去（豆包这类输入法另有办法送字，所以还能打）。
/// 每次显示前把第一响应者校正到 `GPUIView`。
pub fn ensure_text_input(ns_window: &NSWindow) {
    let Some(root) = ns_window.contentView() else {
        return;
    };
    let Some(target) = find_gpui_view(&root) else {
        eprintln!("helmp: 面板里找不到 GPUIView，文字输入可能不可用");
        return;
    };
    let already = ns_window
        .firstResponder()
        .is_some_and(|current| std::ptr::eq(Retained::as_ptr(&current).cast::<()>(), Retained::as_ptr(&target).cast::<()>()));
    if !already {
        let ok = ns_window.makeFirstResponder(Some(&target));
        crate::trace::log(format!("第一响应者改为 GPUIView：{ok}"));
    }
}

/// 深度优先找类名（或父类名）为 GPUIView 的视图（AccessKit 可能把它换成动态子类）。
fn find_gpui_view(view: &objc2_app_kit::NSView) -> Option<Retained<objc2_app_kit::NSView>> {
    let mut class = Some(view.class());
    while let Some(c) = class {
        if c.name().to_bytes() == b"GPUIView" {
            return Some(objc2::Message::retain(view));
        }
        class = c.superclass();
    }
    view.subviews().iter().find_map(|child| find_gpui_view(&child))
}

/// 诊断：第一响应者的输入上下文是否存在、App 是否激活（ABC 等键盘布局靠输入上下文插字）。
fn input_context_state(ns_window: &NSWindow) -> String {
    let responder = ns_window.firstResponder();
    let class = responder
        .as_ref()
        .map(|r| r.class().name().to_string_lossy().into_owned());
    let context = responder
        .and_then(|r| r.downcast::<objc2_app_kit::NSView>().ok())
        .and_then(|view| view.inputContext());
    let active = MainThreadMarker::new()
        .map(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isActive());
    format!(
        "first_responder={class:?} input_context={} app_active={active:?}",
        context.is_some()
    )
}

/// 把面板改成「会激活 App」的面板（去掉 NonactivatingPanel）。
///
/// macOS 只给激活的 App 建立输入法组字会话：非激活面板虽然能成为 key window、收得到按键，
/// 豆包、系统拼音等输入法却只会把字母原样上屏，打不出中文（实测：同一面板里的原生
/// NSTextField 也一样，去掉这个样式后组字恢复正常）。Alfred、Raycast 这类启动器也是唤起时
/// 激活自己、收起时把焦点还给原来的 App——见 [`remember_previous_app`] / [`restore_previous_app`]。
/// 在面板创建后调用一次；授权浮窗不需要打字，仍保持非激活。同时去掉标题栏，见 [`panel_style_mask`]。
pub fn make_activating(window: &Window) {
    let Some(ns_window) = ns_window(window) else {
        eprintln!("helmp: 无法取得 NSWindow，面板保持非激活（中文输入法可能无法组字）");
        return;
    };
    ns_window.setStyleMask(panel_style_mask(ns_window.styleMask()));
    ns_window.invalidateShadow();
}

/// 面板的窗口样式：去掉 NonactivatingPanel（见 [`make_activating`]），也去掉标题栏。
///
/// GPUI 的 `titlebar: None` 并不是无边框：窗口仍是 Titled，只是标题栏透明、标题隐藏，顶上 32 pt
/// 留着一整套 AppKit 标题栏视图。面板成为激活 App 的 key window 后，系统可以随时在那里放出
/// 红绿灯按钮（用户实际看到了面板左上角的关闭 / 最小化 / 缩放）。启动器面板不需要标题栏：
/// 去掉 Titled 后 AppKit 根本不建标题栏，也就不可能再长出按钮。键盘焦点不受影响——GPUI 的面板类
/// 自己声明能成为 key window（截图遮罩同样是无边框窗口，照样收键盘）；圆角和毛玻璃由
/// [`install_glass`] 的视图提供，不依赖标题栏。
pub fn panel_style_mask(mask: objc2_app_kit::NSWindowStyleMask) -> objc2_app_kit::NSWindowStyleMask {
    use objc2_app_kit::NSWindowStyleMask as M;
    let mut mask = mask;
    mask.remove(
        M::NonactivatingPanel | M::Titled | M::Closable | M::Miniaturizable | M::Resizable,
    );
    mask
}

/// 自检报告：面板有没有标题栏、是不是激活型面板、有哪些红绿灯按钮看得见。
pub fn chrome_state(window: &Window) -> String {
    use objc2_app_kit::{NSWindowButton, NSWindowStyleMask};
    let Some(ns_window) = ns_window(window) else {
        return "no-ns-window".into();
    };
    let mask = ns_window.styleMask();
    let buttons: Vec<&str> = [
        (NSWindowButton::CloseButton, "close"),
        (NSWindowButton::MiniaturizeButton, "minimize"),
        (NSWindowButton::ZoomButton, "zoom"),
    ]
    .into_iter()
    .filter(|(kind, _)| {
        ns_window
            .standardWindowButton(*kind)
            .is_some_and(|button| !button.isHiddenOrHasHiddenAncestor())
    })
    .map(|(_, name)| name)
    .collect();
    format!(
        "titled={} nonactivating={} buttons=[{}]",
        mask.contains(NSWindowStyleMask::Titled),
        mask.contains(NSWindowStyleMask::NonactivatingPanel),
        buttons.join(",")
    )
}

/// 唤起前的前台 App（不是 Helmp 自己时）的 pid：收起时把焦点还给它。
static PREVIOUS_APP: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// 面板最近一次收起时把焦点还给了谁。截图等命令从面板里执行时，面板先收起、再开截图界面，
/// 截图界面关闭时要把焦点还给同一个 App（见 [`app_to_return_to`]）。
static LAST_RETURNED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// 此刻的前台 App（不是 Helmp 自己时）的 pid，否则 0。
fn frontmost_other_app() -> i32 {
    let me = std::process::id();
    objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
        .filter(|pid| u32::try_from(*pid).ok() != Some(me))
        .unwrap_or(0)
}

/// 下一次唤起面板时，前台若是 Helmp 自己（从识别结果窗口点「翻译」），就当作是从这个 App 唤起的。
static HANDED_OVER: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn remember_previous_app() {
    let handed_over = HANDED_OVER.swap(0, Ordering::Relaxed);
    let pid = match frontmost_other_app() {
        0 => handed_over,
        pid => pid,
    };
    PREVIOUS_APP.store(pid, Ordering::Relaxed);
}

/// Helmp 自己的窗口（识别结果）要接着唤起面板：面板收起时把焦点还给 `pid`（截图前的 App），
/// 而不是留在 Helmp。
pub fn hand_over_previous_app(pid: i32) {
    HANDED_OVER.store(pid, Ordering::Relaxed);
}

/// 不经面板、自己抢焦点的界面（截图遮罩、识别结果窗口）打开前调用：关闭时该把焦点还给谁。
/// 此刻前台是别的 App 就是它；是 Helmp 自己（命令是在面板里执行的，面板刚收起、前台还没换过来），
/// 就是面板收起时还回去的那个 App。0 表示留在 Helmp。
pub fn app_to_return_to() -> i32 {
    match frontmost_other_app() {
        0 => LAST_RETURNED.load(Ordering::Relaxed),
        pid => pid,
    }
}

/// 收起面板后把焦点还给唤起前的 App，见 [`return_focus`]。
fn restore_previous_app(panel: &NSWindow) {
    let pid = PREVIOUS_APP.swap(0, Ordering::Relaxed);
    LAST_RETURNED.store(pid, Ordering::Relaxed);
    if pid != 0 {
        *PASTE_TARGET.lock().expect("paste target poisoned") = Some((pid, std::time::Instant::now()));
    }
    return_focus(pid, Some(panel));
}

/// 面板收起时把焦点还给了谁、什么时候。面板里执行的粘贴类动作（剪贴板、片段、表情、替换译文）
/// 发 ⌘V 前要等的就是这个 App 回到前台；不能只看「前台不是 Helmp」——用户这时点了别的 App，
/// ⌘V 就会贴进不相干的地方。
static PASTE_TARGET: std::sync::Mutex<Option<(i32, std::time::Instant)>> = std::sync::Mutex::new(None);
/// 面板收起后多久内发的键算「从面板里执行的动作」发的（剪贴板粘贴从收起到发键约 0.1 秒）。过期后
/// （跑得久的插件脚本、全局快捷键取词）不再认这个目标，退回「前台不是 Helmp 就发」。取短一些：Esc 收起后
/// 马上换到别的 App 按取词快捷键时，过期前只会报「焦点没回来」，不会发错地方。
const PASTE_TARGET_TTL: std::time::Duration = std::time::Duration::from_secs(2);

/// 刚从面板里执行的动作要把按键发给哪个 App（取走，只用一次）。超过 [`PASTE_TARGET_TTL`] 或面板没还过焦点时为 None。
pub fn take_paste_target() -> Option<i32> {
    PASTE_TARGET
        .lock()
        .expect("paste target poisoned")
        .take()
        .filter(|(_, at)| at.elapsed() < PASTE_TARGET_TTL)
        .map(|(pid, _)| pid)
}

/// 关掉一个 Helmp 窗口后把焦点还给 `pid`：还有别的 Helmp 窗口（设置、欢迎页）开着时只激活那个 App，
/// 否则隐藏 Helmp（系统会把前台还给上一个 App，和 Alfred 的做法一样）。`closing` 是正在关的窗口，不算「别的」；
/// 非激活面板（钉图、提示）也不算，它们设了 `canHide = false`，隐藏 Helmp 时照样留在屏幕上。
pub fn return_focus(pid: i32, closing: Option<&NSWindow>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        return;
    }
    if pid == 0 {
        // 从 Helmp 自己的窗口（如设置）里唤起的：留在 Helmp。
        return;
    }
    let other_windows = app.windows().iter().any(|window| {
        !closing.is_some_and(|closing| std::ptr::eq(&*window, closing))
            && window.isVisible()
            && !window.styleMask().contains(objc2_app_kit::NSWindowStyleMask::NonactivatingPanel)
    });
    if other_windows {
        if let Some(previous) =
            objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        {
            #[allow(deprecated)]
            previous.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::empty());
        }
    } else {
        app.hide(None);
    }
}

static FALLBACK_LOGGED: AtomicBool = AtomicBool::new(false);

pub fn hide(window: &mut Window) {
    match ns_window(window) {
        Some(ns_window) => {
            ns_window.orderOut(None);
            // 唤起时若退回过非激活面板（见 verify_focus），恢复成激活型，下次唤起照常激活 App、输入法能组字。
            if is_nonactivating(&ns_window) {
                ns_window.setStyleMask(panel_style_mask(ns_window.styleMask()));
            }
            restore_previous_app(&ns_window);
        }
        // 拿不到原生窗口说明平台层变了，大声报出来而不是假装隐藏成功。
        None => eprintln!("helmp: 无法取得 NSWindow，面板未隐藏"),
    }
}

/// 按配置把面板挪到目标屏幕上。拿不到屏幕信息时保持原位并说明。
fn position(ns_window: &NSWindow) {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("helmp: 不在主线程，面板不重新定位");
        return;
    };
    let screens: Vec<(NSRect, NSRect)> = NSScreen::screens(mtm)
        .iter()
        .map(|screen| (screen.frame(), screen.visibleFrame()))
        .collect();
    let frames: Vec<NSRect> = screens.iter().map(|(frame, _)| *frame).collect();
    let prefer = crate::config::get().general.panel_screen;
    let Some(index) = pick_screen(&frames, NSEvent::mouseLocation(), prefer) else {
        eprintln!("helmp: 没有可用的屏幕，面板不重新定位");
        return;
    };
    let (_, visible) = screens[index];
    let origin = panel_origin(visible, ns_window.frame().size);
    crate::trace::log(format!(
        "panel.position screen={index} origin=({}, {})",
        origin.x, origin.y
    ));
    ns_window.setFrameOrigin(origin);
}

/// 选屏。`frames` 是 `NSScreen.screens` 的 frame（AppKit 全局坐标，原点在主屏左下，
/// y 向上；第一个是带菜单栏的主屏）。鼠标不在任何屏上（理论上不会）时退回主屏。
pub fn pick_screen(frames: &[NSRect], mouse: NSPoint, prefer: PanelScreen) -> Option<usize> {
    if frames.is_empty() {
        return None;
    }
    if prefer == PanelScreen::Primary {
        return Some(0);
    }
    // 包含右 / 上边界：鼠标顶到屏幕最上沿时 y 恰好等于 maxY，NSPointInRect 会判为不在屏内。
    let contains = |rect: &NSRect| {
        mouse.x >= rect.origin.x
            && mouse.x <= rect.origin.x + rect.size.width
            && mouse.y >= rect.origin.y
            && mouse.y <= rect.origin.y + rect.size.height
    };
    Some(frames.iter().position(contains).unwrap_or(0))
}

/// 面板左下角在 AppKit 坐标里的位置：在 `visible`（屏幕去掉菜单栏和 Dock 的区域）里水平居中，
/// 顶边位于自上而下 1/4 处；放不下时贴着可见区域，宁可超出底部也不盖住菜单栏。
pub fn panel_origin(visible: NSRect, size: NSSize) -> NSPoint {
    let x = visible.origin.x + (visible.size.width - size.width) / 2.0;
    let top_edge = visible.origin.y + visible.size.height;
    let top = top_edge - visible.size.height / 4.0;
    let mut y = top - size.height;
    if y < visible.origin.y {
        y = visible.origin.y;
    }
    if y + size.height > top_edge {
        y = top_edge - size.height;
    }
    NSPoint::new(x.round(), y.round())
}

/// 以水平中心和顶边为锚点调整窗口尺寸（AppKit 坐标原点在左下，y 向上）。
fn frame_keeping_top_center(frame: NSRect, size: NSSize) -> NSRect {
    let x = frame.origin.x + (frame.size.width - size.width) / 2.0;
    let top = frame.origin.y + frame.size.height;
    NSRect::new(NSPoint::new(x, top - size.height), size)
}

/// 高度动画的缓动：ease-out（三次方），`t` 在 0..=1。
pub fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 系统设置里开了「减少动态效果」：面板改高度不做动画，直接跳。
pub fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// 调整面板宽高，返回实际尺寸。
///
/// 不能在 GPUI 的窗口 update 里调用：改 frame 会同步触发 GPUI 的 resize 回调，回调要再借一次 App
/// （GPUI 自己的 `Window::resize` 也是排到下一轮主线程任务里做的）。调用方在前台异步任务里调用。
pub fn set_size(ns_window: &NSWindow, size: NSSize) -> NSSize {
    let frame = frame_keeping_top_center(ns_window.frame(), size);
    ns_window.setFrame_display(frame, ns_window.isVisible());
    // 阴影跟着圆角遮罩形状走，尺寸变了要重新算。
    ns_window.invalidateShadow();
    ns_window.frame().size
}

/// 把面板此刻的画面存成 PNG（图形自检用它截 README 配图）。
///
/// 系统截图接口（CGWindowListCreateImage / ScreenCaptureKit）连自己的窗口都要屏幕录制权限，
/// 所以这里让 GPUI 把当前状态离屏画一遍再读回像素。只有 GPUI 画的内容层（预乘 alpha）：
/// 毛玻璃是系统合成的，不在图里，背景是半透明的，配图时需要自己垫底色。
#[cfg(feature = "readme-shots")]
pub fn snapshot(window: &mut Window, cx: &mut App, path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context as _;
    // 屏幕外的窗口不会自己出新帧，截之前先按当前状态画一帧。
    window.draw(cx).clear(cx);
    let image = window.render_to_image()?;
    image
        .save(path)
        .with_context(|| format!("写入 {}", path.display()))
}

#[cfg(not(feature = "readme-shots"))]
pub fn snapshot(_window: &mut Window, _cx: &mut App, _path: &std::path::Path) -> anyhow::Result<()> {
    anyhow::bail!("截图需要用 `--features readme-shots` 编译")
}

pub fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: AppKit 句柄里的 ns_view 是 GPUI 持有的、仍然存活的 NSView；
    // 我们只在主线程（GPUI 的窗口回调里）借用它。
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

#[cfg(test)]
mod tests {
    // gpui_kit::* 里也有一个 `test` 属性宏，经 `super::*` 引入后会遮住标准库的。
    use core::prelude::v1::test;

    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    /// 主屏 1512×982 在原点；外接屏 2560×1440 在右侧且底边更低；第三块竖屏在主屏上方。
    fn screens() -> Vec<NSRect> {
        vec![
            rect(0.0, 0.0, 1512.0, 982.0),
            rect(1512.0, -300.0, 2560.0, 1440.0),
            rect(200.0, 982.0, 1080.0, 1920.0),
        ]
    }

    #[test]
    fn follows_the_mouse_across_screens() {
        // 多屏用户在哪块屏上按快捷键，面板就该出现在哪块屏上；选错屏等于面板「没出来」。
        let frames = screens();
        let at = |x, y| pick_screen(&frames, NSPoint::new(x, y), PanelScreen::Mouse);
        assert_eq!(at(100.0, 100.0), Some(0));
        // 外接屏在主屏原点以下的部分（AppKit y 为负）。
        assert_eq!(at(2000.0, -200.0), Some(1));
        // 主屏上方的竖屏。
        assert_eq!(at(500.0, 2500.0), Some(2));
        // 鼠标顶到竖屏最上沿：y == maxY 仍算在这块屏上。
        assert_eq!(at(500.0, 982.0 + 1920.0), Some(2));
        // 不在任何屏上时退回主屏。
        assert_eq!(at(-5000.0, 0.0), Some(0));
    }

    #[test]
    fn primary_preference_ignores_the_mouse() {
        // 用户选了「主屏幕」，鼠标在副屏上也要回到主屏。
        let frames = screens();
        let mouse = NSPoint::new(2000.0, 0.0);
        assert_eq!(pick_screen(&frames, mouse, PanelScreen::Primary), Some(0));
        assert_eq!(pick_screen(&[], mouse, PanelScreen::Mouse), None);
    }

    #[test]
    fn centers_horizontally_with_top_at_a_quarter() {
        // 类 Spotlight：水平居中、顶边在可见区域上 1/4 处。
        // 主屏可见区域去掉了 37 的菜单栏：y 0..945。
        let visible = rect(0.0, 0.0, 1512.0, 945.0);
        let origin = panel_origin(visible, NSSize::new(880.0, 540.0));
        assert_eq!(origin.x, 316.0);
        // 顶边 = 945 - 945/4 = 708.75，左下角 y = 708.75 - 540 = 168.75 → 169。
        assert_eq!(origin.y, 169.0);
    }

    #[test]
    fn positions_on_a_secondary_screen_with_negative_origin() {
        // 副屏的坐标可以是负数；算错就会把面板放到两块屏之间。
        let visible = rect(1512.0, -300.0, 2560.0, 1415.0);
        let size = NSSize::new(880.0, 540.0);
        let origin = panel_origin(visible, size);
        assert_eq!(origin.x, 1512.0 + 840.0);
        let top = origin.y + size.height;
        let expected_top = -300.0 + 1415.0 - 1415.0 / 4.0;
        assert!((top - expected_top).abs() <= 0.5, "top={top}");
        assert!(origin.x >= visible.origin.x);
        assert!(origin.x + size.width <= visible.origin.x + visible.size.width);
    }

    #[test]
    fn panel_mask_has_no_title_bar_and_activates_the_app() {
        // GPUI 给 PopUp 窗口的样式（Titled | FullSizeContentView | NonactivatingPanel）：
        // 留着 Titled，系统就能在面板左上角放出红绿灯；留着 NonactivatingPanel，中文输入法就组不了字。
        use objc2_app_kit::NSWindowStyleMask as M;
        let gpui_popup = M::Titled | M::FullSizeContentView | M::NonactivatingPanel;
        let mask = panel_style_mask(gpui_popup);
        assert!(!mask.contains(M::Titled), "面板不能有标题栏");
        assert!(!mask.contains(M::NonactivatingPanel), "面板必须激活 App，输入法才能组字");
        // 哪怕以后 GPUI 带上了可关闭 / 最小化 / 缩放，这些会长出按钮的样式也都去掉。
        let mask = panel_style_mask(gpui_popup | M::Closable | M::Miniaturizable | M::Resizable);
        assert_eq!(mask & (M::Closable | M::Miniaturizable | M::Resizable | M::Titled), M::Borderless);
    }

    #[test]
    fn keys_reach_the_panel_only_when_it_really_has_the_keyboard() {
        // 正常唤起：面板是 key、Helmp 已激活、系统输入上下文是面板的。
        assert!(receives_keys(true, true, false, true));
        // CARM-340：系统没让 Helmp 到前台，面板摆上了屏幕但不是 key —— 用户看得到面板却打不了字，必须判为没键盘。
        assert!(!receives_keys(false, false, false, false));
        // 面板是 key 但 App 没激活：按键进的是前台那个 App。
        assert!(!receives_keys(true, false, false, false));
        // 窗口、App 都对，输入上下文却不是面板的：字插不进输入框。
        assert!(!receives_keys(true, true, false, false));
        // 退回非激活面板后：不需要 App 激活也收键盘（Spotlight 式），这正是兜底要达到的状态。
        assert!(receives_keys(true, false, true, false));
        // 非激活面板不是 key 时仍然没有键盘（锁屏时就是这样）。
        assert!(!receives_keys(false, false, true, false));
    }

    #[test]
    fn growing_keeps_the_top_edge_still() {
        // 打字时面板只往下长：顶边一动，搜索框就跟着跳，用户正在打字的位置会挪走。
        let frame = rect(456.0, 648.0, 600.0, 60.0);
        let grown = frame_keeping_top_center(frame, NSSize::new(600.0, 520.0));
        assert_eq!(grown.origin.y + grown.size.height, 708.0);
        assert_eq!(grown.origin.x, frame.origin.x);
        assert_eq!(grown.size.width, frame.size.width);
        assert_eq!(grown.size.height, 520.0);
        // 根搜索已长到 520 时进入功能页，宽度仍需要从中心向两侧展开。
        let expanded = frame_keeping_top_center(grown, NSSize::new(720.0, 520.0));
        assert_eq!(expanded, rect(396.0, 188.0, 720.0, 520.0));
        assert_eq!(frame_keeping_top_center(expanded, grown.size), grown);
        assert_eq!(frame_keeping_top_center(expanded, frame.size), frame);
    }

    #[test]
    fn height_animation_eases_out_and_lands_exactly() {
        // 120 ms 的 ease-out：一开始就明显在动（跟手），结尾慢下来，终点不能差一点点（会留下一条缝）。
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.25) > 0.5, "前 1/4 时间应走完一半以上");
        assert_eq!(ease_out(2.0), 1.0);
        assert_eq!(ease_out(-1.0), 0.0);
    }

    #[test]
    fn small_screen_never_covers_the_menu_bar() {
        // 可见区域比面板还矮时，宁可超出底部，也不能盖住菜单栏（那样就点不到菜单栏图标了）。
        let visible = rect(0.0, 0.0, 1024.0, 500.0);
        let size = NSSize::new(880.0, 540.0);
        let origin = panel_origin(visible, size);
        assert_eq!(origin.y + size.height, 500.0);
        // 稍矮一点的屏幕：1/4 处放不下时贴底，但仍完整在可见区域内。
        let visible = rect(0.0, 0.0, 1024.0, 600.0);
        let origin = panel_origin(visible, size);
        assert_eq!(origin.y, 0.0);
    }
}
