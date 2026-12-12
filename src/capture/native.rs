//! 截图界面各窗口的原生设置：GPUI 只给出带标题栏样式的面板，这里改成无边框、调层级、摆位置，
//! 并在 GPUI 视图下面垫一层 NSImageView 显示截图（整屏冻结图可能有 5K，交给 Core Animation 画，
//! 不进 GPUI 的纹理图集；钉图同理）。GPUI 只画半透明的选区、工具栏这些内容。

use std::ffi::c_void;

use gpui_kit::Window;
use objc2::rc::Retained;
use objc2::{AnyThread as _, MainThreadMarker};
use objc2_app_kit::{
    NSColor, NSCursor, NSImage, NSImageScaling, NSImageView, NSPopUpMenuWindowLevel,
    NSScreenSaverWindowLevel, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSData, NSNumber, NSPoint, NSRect, NSSize, NSString};

use super::geometry::Rect;
use super::pointer::Pointer;

/// 截图窗口的种类，决定层级、能否激活 Helmp、隐藏 Helmp 时是否留下。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 冻结屏幕的遮罩：盖住菜单栏和程序坞（屏保层级），激活 Helmp 拿键盘。
    Overlay,
    /// 识别结果窗口：浮在其他 App 上面，拿键盘（回车复制、Esc 关闭）。非激活面板：Helmp 没被激活时也收得到键；
    /// Helmp 隐藏时也留着。
    Result,
    /// 钉图：始终置顶，点它不激活 Helmp（不打断用户在别的 App 里的输入），Helmp 隐藏时也留着。
    Pin,
    /// 「已复制」之类的提示：不接收鼠标，一会儿自己消失。
    Toast,
    /// 录屏时选区外的红框：不接收鼠标、不抢焦点、没有阴影，Helmp 隐藏时也留着。
    Frame,
}

/// 窗口创建后调用一次：去掉标题栏样式、设层级与跨桌面行为、摆到 `frame`（AppKit 全局坐标）。
/// `offscreen`（图形自检）时摆到屏幕外，并且不前置成 key window，不抢用户的键盘。
pub fn setup(window: &Window, kind: Kind, frame: Rect, offscreen: bool) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        eprintln!("helmp: 截图窗口取不到 NSWindow，无法设置层级和位置");
        return;
    };
    // 无边框：带标题栏样式的窗口会被系统限制在菜单栏下面，盖不住整块屏幕。
    // 去掉 NonactivatingPanel 的窗口会激活 Helmp（要键盘的遮罩）；钉图、提示和识别结果保留它。
    // 识别结果（CARM-88）：激活型窗口只有 Helmp 是前台 App 时才收得到键。激活被 WindowServer 拒绝、
    // 或前台被别的 App 拿走时，它仍是 Helmp 的 key window（isKeyWindow 为真，补救检查看不出来），
    // 按键却进了前台 App，Esc 关不掉。非激活面板不依赖 App 激活就能成为 key、直接收键（Spotlight 式），
    // 结果窗口是只读的，不需要输入法组字。
    let mut mask = NSWindowStyleMask::Borderless;
    if matches!(kind, Kind::Pin | Kind::Toast | Kind::Result | Kind::Frame) {
        mask |= NSWindowStyleMask::NonactivatingPanel;
    }
    ns_window.setStyleMask(mask);
    let level: NSWindowLevel = match kind {
        Kind::Overlay => NSScreenSaverWindowLevel,
        _ => NSPopUpMenuWindowLevel,
    };
    ns_window.setLevel(level);
    // GPUI 的弹出窗口默认有 AppKit 工具窗口动画。截图遮罩就绪后要立即显示；钉图、提示、识别结果、红框
    // 也都关掉：同一套截图界面里不能有的窗口瞬间出现、有的带系统动画。提示的淡出由 `fade_out` 自己做。
    ns_window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    // NSPanel 默认在 App 失去前台时隐藏：钉图、结果窗口必须一直留着，用户随时能看到。
    ns_window.setHidesOnDeactivate(false);
    // 隐藏 Helmp（把焦点还给别的 App）时钉图、提示和识别结果要留在屏幕上：识别结果开着时
    // 唤起再收起启动面板，面板交还前台会隐藏 Helmp，结果窗口不能跟着消失（CARM-539）。
    ns_window.setCanHide(!matches!(kind, Kind::Pin | Kind::Toast | Kind::Result | Kind::Frame));
    ns_window.setOpaque(false);
    ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
    ns_window.setHasShadow(matches!(kind, Kind::Pin | Kind::Result | Kind::Toast));
    if matches!(kind, Kind::Toast | Kind::Frame) {
        ns_window.setIgnoresMouseEvents(true);
    }
    let rect = if offscreen {
        NSRect::new(
            NSPoint::new(-20000.0, -20000.0),
            NSSize::new(frame.w, frame.h),
        )
    } else {
        ns_rect(frame)
    };
    ns_window.setFrame_display(rect, true);
    ns_window.invalidateShadow();
}

/// 整个窗口（连阴影）的不透明度，0–1。提示消失前淡出用。
pub fn set_alpha(window: &Window, alpha: f64) {
    if let Some(ns_window) = crate::panel::ns_window(window) {
        ns_window.setAlphaValue(alpha.clamp(0.0, 1.0));
    }
}

pub fn ns_rect(rect: Rect) -> NSRect {
    NSRect::new(NSPoint::new(rect.x, rect.y), NSSize::new(rect.w, rect.h))
}

/// 前置窗口。`key`：成为 key window 并激活 Helmp（遮罩、结果窗口要键盘）；否则只是不抢焦点地浮到最前
/// （钉图、提示）。无论哪种，都用 orderFrontRegardless：Helmp 不在前台时窗口也必须出现。
pub fn present(window: &Window, key: bool, offscreen: bool) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    ns_window.orderFrontRegardless();
    if key && !offscreen {
        if let Some(mtm) = MainThreadMarker::new() {
            #[allow(deprecated)]
            objc2_app_kit::NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        }
        ns_window.makeKeyAndOrderFront(None);
    }
    crate::panel::ensure_text_input(&ns_window);
}

/// 暂时收起 / 重新显示（另存为面板出现期间，屏保层级的遮罩会盖住它）。
pub fn set_visible(window: &Window, visible: bool, offscreen: bool) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    if visible {
        present(window, true, offscreen);
    } else {
        ns_window.orderOut(None);
    }
}

/// 在 GPUI 视图下面垫一层图片：`size` 是点尺寸，图片按它铺满（Retina 截图 2 倍像素正好清晰）。
pub fn underlay_image(window: &Window, image: &CGImage, size: (f64, f64)) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let image = NSImage::initWithCGImage_size(NSImage::alloc(), image, NSSize::new(size.0, size.1));
    underlay(window, &image, size, mtm);
}

/// 钉图的图片来自已经编码的 PNG。
pub fn underlay_png(window: &Window, png: &[u8], size: (f64, f64)) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    match NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) {
        Some(image) => underlay(window, &image, size, mtm),
        None => eprintln!("helmp: 钉图的图片无法解码"),
    }
}

fn underlay(window: &Window, image: &NSImage, size: (f64, f64), mtm: MainThreadMarker) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    let Some(content) = ns_window.contentView() else {
        eprintln!("helmp: 截图窗口没有 contentView，画不出截图");
        return;
    };
    let size = NSSize::new(size.0, size.1);
    image.setSize(size);
    let view: Retained<NSImageView> = NSImageView::imageViewWithImage(image, mtm);
    view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    view.setFrame(content.bounds());
    view.setAutoresizingMask(
        objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
            | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    // GPUI 的视图是 contentView 的第一个子视图：图片插到它下面。
    let gpui = content.subviews().firstObject();
    content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, gpui.as_deref());
}

/// 窗口现在的位置（AppKit 全局坐标）。
pub fn frame(window: &Window) -> Option<Rect> {
    let frame = crate::panel::ns_window(window)?.frame();
    Some(Rect::new(
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ))
}

/// 在 GPUI 的更新之外读写窗口 frame 的句柄。钉图缩放用：垫在下面的图片随 contentView 一起缩放。
///
/// 只能在 GPUI 的更新之外改：改 frame 时 GPUI 同步收到尺寸变化并要借用整个 App 去更新视口大小，
/// 要是此刻还在 App 的更新里（滚轮事件、`cx.defer` 都是），借用失败、只记一行日志，布局和悬停、
/// 滚动的响应区域就停在旧尺寸。所以由前台任务在主线程空下来时调用 [`FrameHandle::set`]。
pub struct FrameHandle(Retained<NSWindow>);

impl FrameHandle {
    pub fn of(window: &Window) -> Option<Self> {
        crate::panel::ns_window(window).map(Self)
    }

    /// 窗口此刻的位置（AppKit 全局坐标）。
    pub fn get(&self) -> Rect {
        let frame = self.0.frame();
        Rect::new(
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        )
    }

    /// 移动 / 缩放窗口到 `frame`（AppKit 全局坐标）。
    pub fn set(&self, frame: Rect) {
        self.0.setFrame_display(ns_rect(frame), true);
        self.0.invalidateShadow();
    }
}

/// 窗口是不是 key window（键盘落在它上面）。
pub fn is_key(window: &Window) -> bool {
    crate::panel::ns_window(window).is_some_and(|ns_window| ns_window.isKeyWindow())
}

/// 是不是非激活面板（不需要 Helmp 激活就能当 key window 收键）。自检用。
pub fn is_nonactivating(window: &Window) -> bool {
    crate::panel::ns_window(window).is_some_and(|ns_window| {
        ns_window
            .styleMask()
            .contains(NSWindowStyleMask::NonactivatingPanel)
    })
}

/// Helmp 此刻是不是前台 App。
pub fn app_is_active() -> bool {
    MainThreadMarker::new()
        .is_some_and(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isActive())
}

/// README 配图 / 自检：GPUI 的离屏渲染只有 GPUI 画的那层，垫在下面的截图（NSImageView）要另外用
/// AppKit 画出来存成 PNG，才能看到钉图缩放后图片本身的样子。
#[cfg(feature = "readme-shots")]
pub fn snapshot_underlay(window: &Window, path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context as _;
    use objc2_app_kit::NSBitmapImageFileType;
    use objc2_foundation::NSDictionary;
    let ns_window = crate::panel::ns_window(window).context("取不到 NSWindow")?;
    let content = ns_window.contentView().context("没有 contentView")?;
    let bounds = content.bounds();
    let rep = content
        .bitmapImageRepForCachingDisplayInRect(bounds)
        .context("建不出位图")?;
    content.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    // SAFETY: 空字典是合法的属性参数。
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .context("编码 PNG 失败")?;
    std::fs::write(path, data.to_vec()).with_context(|| format!("写入 {}", path.display()))
}

/// 鼠标此刻的位置（AppKit 全局坐标）：遮罩出现时让鼠标所在屏的那块成为 key window。
pub fn mouse_location() -> (f64, f64) {
    let p = objc2_app_kit::NSEvent::mouseLocation();
    (p.x, p.y)
}

/// 窗口所在屏幕的 frame 与 visibleFrame（AppKit 全局坐标）。钉图上识别文字时摆放结果窗口用。
pub fn screen_of(window: &Window) -> Option<(Rect, Rect)> {
    let screen = crate::panel::ns_window(window)?.screen()?;
    let rect = |r: NSRect| Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height);
    Some((rect(screen.frame()), rect(screen.visibleFrame())))
}

/// 窗口此刻有没有真的出现在用户眼前，以及判断依据（日志、Sentry 用）。
/// 全屏 App 的 Space 里调不起截图时（CARM-86），靠它分辨是窗口没显示、显示在了别的 Space，还是 Helmp 没被激活。
pub struct Presence {
    pub shown: bool,
    pub detail: String,
}

pub fn presence(window: &Window) -> Presence {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return Presence {
            shown: false,
            detail: "no NSWindow".into(),
        };
    };
    let visible = ns_window.isVisible();
    let on_active_space = ns_window.isOnActiveSpace();
    let front = objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string());
    Presence {
        shown: visible && on_active_space,
        detail: format!(
            "visible={visible} on_active_space={on_active_space} key={} app_active={} level={} behavior={:#x} front={front:?}",
            ns_window.isKeyWindow(),
            app_is_active(),
            ns_window.level(),
            ns_window.collectionBehavior().0,
        ),
    }
}

/// 把截图遮罩的指针设成 `pointer`（鼠标在选区 / 遮罩区域上时，每次移动、按下、松开后调用）。
///
/// 不走 GPUI 的 `cursor()`：GPUI 在 macOS 上只给 **key window** 设指针（改它的 cursor rects），
/// 鼠标在另一块屏的遮罩上、或者 Helmp 没真正拿到前台时，指针一直是别的 App 留下的箭头；
/// GPUI 也没有四向移动指针。这里直接 `[NSCursor set]`，并关掉这个窗口的 cursor rects，
/// 免得 AppKit 下一轮按 GPUI 记的样式把它改回去。鼠标移到工具栏这类 GPUI 控件上时用 [`release_pointer`] 交还。
pub fn set_pointer(window: &Window, pointer: Pointer) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    if ns_window.areCursorRectsEnabled() {
        ns_window.disableCursorRects();
    }
    sets_cursor_in_background();
    cursor(pointer).set();
}

/// 鼠标移到工具栏、提示条上的按钮和输入框上：指针交还给 GPUI（手形、I 形光标照旧）。
pub fn release_pointer(window: &Window) {
    let Some(ns_window) = crate::panel::ns_window(window) else {
        return;
    };
    if ns_window.areCursorRectsEnabled() {
        return;
    }
    ns_window.enableCursorRects();
    // GPUI 在 cursor rects 关着时改过的样式要重新生效：让 AppKit 重建各视图的 cursor rects。
    if let Some(content) = ns_window.contentView() {
        for view in content.subviews().iter() {
            ns_window.invalidateCursorRectsForView(&view);
        }
    }
}

fn cursor(pointer: Pointer) -> Retained<NSCursor> {
    use objc2_app_kit::NSCursorFrameResizeDirections as Directions;
    use objc2_app_kit::NSCursorFrameResizePosition as Position;
    // 边和角用 macOS 15 起的公开接口 frameResizeCursor（Helmp 最低支持 15.0），就是拉窗口边框时的那套指针。
    let frame = |position| NSCursor::frameResizeCursorFromPosition_inDirections(position, Directions::All);
    match pointer {
        Pointer::Crosshair => NSCursor::crosshairCursor(),
        Pointer::Move => move_cursor(),
        Pointer::ResizeUpDown => frame(Position::Top),
        Pointer::ResizeLeftRight => frame(Position::Left),
        Pointer::ResizeNorthWestSouthEast => frame(Position::TopLeft),
        Pointer::ResizeNorthEastSouthWest => frame(Position::TopRight),
        Pointer::IBeam => NSCursor::IBeamCursor(),
        Pointer::OpenHand => NSCursor::openHandCursor(),
        Pointer::ClosedHand => NSCursor::closedHandCursor(),
    }
}

/// 系统自带的四向移动指针。AppKit 没有公开的「移动」指针；私有的 `+[NSCursor _moveCursor]` 在 macOS 27 上
/// 一调就抛 NSInvalidArgumentException（实测），不能用。改用系统 HIServices 里的 `move` 指针图（矢量 PDF），
/// 配上它 info.plist 里写的热点 (12, 12)。万一哪个系统版本没有这个文件，
/// 退回张开的手（以前的样子，至少仍提示「可以拖」），并报一次。
fn move_cursor() -> Retained<NSCursor> {
    const MOVE_PDF: &str = "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/Frameworks/HIServices.framework/Versions/A/Resources/cursors/move/cursor.pdf";
    thread_local! {
        static MOVE: Option<Retained<NSCursor>> = {
            let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(MOVE_PDF));
            if image.is_none() {
                let err = anyhow::anyhow!("系统里没有四向移动指针图：{MOVE_PDF}");
                eprintln!("helmp: {err}");
                crate::telemetry::report("capture.move_cursor_missing", &err);
            }
            image.map(|image| {
                NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, NSPoint::new(12.0, 12.0))
            })
        };
    }
    MOVE.with(|cursor| cursor.clone()).unwrap_or_else(NSCursor::openHandCursor)
}

/// 让 Helmp 不在前台时也能改指针（一个进程设一次）。
///
/// 截图遮罩只要求成为 key window 收键；激活被 WindowServer 拒绝、或者遮罩出现后前台被别的进程拿走时
/// （实测出现过：遮罩还在、键盘也在，`frontmostApplication` 却是别的 App），WindowServer 只认前台 App
/// 改的指针，`[NSCursor set]` 不生效。`SetsCursorInBackground` 是 SkyLight 的连接属性，
/// 接口是私有的，所以运行时用 dlsym 找，找不到就跳过（只是退回到只有前台时才变）。
fn sets_cursor_in_background() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        type DefaultConnection = unsafe extern "C" fn() -> i32;
        type SetProperty = unsafe extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32;
        // SAFETY: dlsym 只做符号查找；名字是以 NUL 结尾的字面量。
        let (connection, set) = unsafe {
            (
                libc::dlsym(libc::RTLD_DEFAULT, c"_CGSDefaultConnection".as_ptr()),
                libc::dlsym(libc::RTLD_DEFAULT, c"CGSSetConnectionProperty".as_ptr()),
            )
        };
        if connection.is_null() || set.is_null() {
            crate::trace::log("capture: 系统没有 CGSSetConnectionProperty，后台时改不了指针");
            return;
        }
        // SAFETY: 两个符号的签名是 SkyLight 多年未变的 C 接口（int 连接号，CFStringRef 键，CFTypeRef 值）；
        // NSString / NSNumber(bool) 与 CFString / CFBoolean 免费桥接，调用期间都活着。
        let error = unsafe {
            let connection: DefaultConnection = std::mem::transmute(connection);
            let set: SetProperty = std::mem::transmute(set);
            let cid = connection();
            let key = NSString::from_str("SetsCursorInBackground");
            let yes = NSNumber::new_bool(true);
            set(cid, cid, Retained::as_ptr(&key).cast(), Retained::as_ptr(&yes).cast())
        };
        if error != 0 {
            crate::trace::log(format!("capture: SetsCursorInBackground 设置失败 {error}"));
        }
    });
}
