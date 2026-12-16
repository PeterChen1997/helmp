//! 按键监听：一个 CGEventTap（会话级，挂在自己线程的 run loop 上）。
//!
//! - 修饰键变化、其他键按下、鼠标按下都转成 [`Event`] 发给主线程，主线程的状态机决定弹出 / 收起。
//! - 只在切换条显示期间（[`VISIBLE`]）、修饰键还按着时吞掉编号键和 Esc；其余事件原样放行，
//!   回调里不做任何耗时的事（系统等回调太久会停掉整个 tap）。
//! - 需要辅助功能权限（能拦截按键的 tap 都要），没有时 `CGEventTapCreate` 返回空。
//! - 切换条被停用时 [`set_modifier`]`(None)` 并停用 tap：不再经过 Helmp。

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU16, Ordering};

use crate::providers::plugins::switcher::Modifier;

/// 发给主线程的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 修饰键状态变了：现在是不是只按着设置的那个修饰键。
    Flags { alone: bool },
    /// 按了别的键或点了鼠标（切换条没显示时）。
    Interrupt,
    /// 切换条显示时按了第几个编号键。
    Select(usize),
    /// 在切换条上点了第几格。
    Click(usize),
    /// 切换条显示时按了 Esc。
    Escape,
}

/// 切换条是否正在显示（主线程写，tap 线程读）。
pub static VISIBLE: AtomicBool = AtomicBool::new(false);
/// 0 = 关闭；其余是 [`Modifier`] 的编号 + 1。
static MODIFIER: AtomicU8 = AtomicU8::new(0);
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static SENDER: OnceLock<async_channel::Sender<Event>> = OnceLock::new();
/// 最近一个被吞掉按下的键：它的抬起也吞掉，前台 App 不会收到孤零零的 keyUp。
static SWALLOWED: AtomicU16 = AtomicU16::new(u16::MAX);

const MODIFIERS: [Modifier; 5] = [
    Modifier::Option,
    Modifier::RightOption,
    Modifier::Command,
    Modifier::RightCommand,
    Modifier::Control,
];

fn current_modifier() -> Option<Modifier> {
    match MODIFIER.load(Ordering::Relaxed) {
        0 => None,
        n => MODIFIERS.get(usize::from(n - 1)).copied(),
    }
}

/// 设置要监听的修饰键；None 表示关闭（同时停用 tap）。
pub fn set_modifier(modifier: Option<Modifier>) {
    let code = modifier
        .and_then(|m| MODIFIERS.iter().position(|x| *x == m))
        .map_or(0, |ix| u8::try_from(ix + 1).unwrap_or(0));
    MODIFIER.store(code, Ordering::Relaxed);
    let tap = TAP.load(Ordering::Relaxed);
    if !tap.is_null() {
        // SAFETY: `tap` 是 CGEventTapCreate 返回的 CFMachPort，创建后一直持有、从不释放。
        unsafe { CGEventTapEnable(tap, code != 0) };
    }
}

pub fn installed() -> bool {
    !TAP.load(Ordering::Relaxed).is_null()
}

// ---------------------------------------------------------------- 键码

/// ANSI 键盘上编号键的虚拟键码（按物理位置，与输入法、键盘布局无关），顺序同 `switcher::KEYS`。
const KEY_CODES: [u16; 36] = [
    0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19, 0x1D, // 1…9, 0
    0x00, 0x0B, 0x08, 0x02, 0x0E, 0x03, 0x05, 0x04, 0x22, 0x26, // A…J
    0x28, 0x25, 0x2E, 0x2D, 0x1F, 0x23, 0x0C, 0x0F, 0x01, 0x11, // K…T
    0x20, 0x09, 0x0D, 0x07, 0x10, 0x06, // U…Z
];
const ESCAPE: u16 = 0x35;

/// 键码 → 第几个编号键。
pub fn key_index(code: u16) -> Option<usize> {
    KEY_CODES.iter().position(|c| *c == code)
}

// ---------------------------------------------------------------- CoreGraphics

type CGEventTapCallBack =
    extern "C" fn(proxy: *mut c_void, kind: u32, event: *mut c_void, user: *mut c_void) -> *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRun();
    static kCFRunLoopCommonModes: *const c_void;
}

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const DEFAULT_OPTIONS: u32 = 0;
const LEFT_MOUSE_DOWN: u32 = 1;
const RIGHT_MOUSE_DOWN: u32 = 3;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const OTHER_MOUSE_DOWN: u32 = 25;
const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;

fn send(event: Event) {
    if let Some(sender) = SENDER.get() {
        let _ = sender.try_send(event);
    }
}

extern "C" fn callback(
    _proxy: *mut c_void,
    kind: u32,
    event: *mut c_void,
    _user: *mut c_void,
) -> *mut c_void {
    if kind == DISABLED_BY_TIMEOUT || kind == DISABLED_BY_USER_INPUT {
        // 系统嫌回调慢或用户输入过多时会停掉 tap：还开着就重新启用。
        let tap = TAP.load(Ordering::Relaxed);
        if !tap.is_null() && current_modifier().is_some() {
            // SAFETY: 同 set_modifier。
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    let Some(modifier) = current_modifier() else {
        return event;
    };
    // SAFETY: 系统传进来的 CGEvent 在回调期间有效。
    let flags = unsafe { CGEventGetFlags(event) };
    match kind {
        FLAGS_CHANGED => send(Event::Flags {
            alone: modifier.held_alone(flags),
        }),
        LEFT_MOUSE_DOWN | RIGHT_MOUSE_DOWN | OTHER_MOUSE_DOWN => send(Event::Interrupt),
        KEY_DOWN | KEY_UP => {
            // SAFETY: 同上。
            let code = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) };
            let code = u16::try_from(code).unwrap_or(u16::MAX);
            if kind == KEY_UP {
                if SWALLOWED.load(Ordering::Relaxed) == code {
                    SWALLOWED.store(u16::MAX, Ordering::Relaxed);
                    return std::ptr::null_mut();
                }
                return event;
            }
            let visible = VISIBLE.load(Ordering::Relaxed);
            if !visible || !modifier.still_held(flags) {
                send(Event::Interrupt);
                return event;
            }
            // SAFETY: 同上。
            let repeat = unsafe { CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT) } != 0;
            let picked = if code == ESCAPE {
                Some(Event::Escape)
            } else {
                key_index(code).map(Event::Select)
            };
            if let Some(picked) = picked {
                SWALLOWED.store(code, Ordering::Relaxed);
                if !repeat {
                    send(picked);
                }
                return std::ptr::null_mut();
            }
        }
        _ => {}
    }
    event
}

/// 创建 tap 并在新线程上跑它的 run loop。已经装过时什么也不做。
/// 没有辅助功能权限时返回错误（不重试，调用方等权限到位后再调）。
pub fn install(sender: async_channel::Sender<Event>) -> anyhow::Result<()> {
    if installed() {
        return Ok(());
    }
    let _ = SENDER.set(sender);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
    std::thread::Builder::new()
        .name("helmp-switcher-tap".into())
        .spawn(move || {
            let mask = (1u64 << KEY_DOWN)
                | (1 << KEY_UP)
                | (1 << FLAGS_CHANGED)
                | (1 << LEFT_MOUSE_DOWN)
                | (1 << RIGHT_MOUSE_DOWN)
                | (1 << OTHER_MOUSE_DOWN);
            // SAFETY: 回调是 'static 的 extern "C" 函数，不用 user_info。
            let tap = unsafe {
                CGEventTapCreate(
                    SESSION_TAP,
                    HEAD_INSERT,
                    DEFAULT_OPTIONS,
                    mask,
                    callback,
                    std::ptr::null_mut(),
                )
            };
            if tap.is_null() {
                let _ = ready_tx.send(false);
                return;
            }
            // SAFETY: tap 有效；run loop source 挂到本线程的 run loop，之后一直运行到进程结束。
            unsafe {
                let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, current_modifier().is_some());
            }
            TAP.store(tap, Ordering::Relaxed);
            let _ = ready_tx.send(true);
            // SAFETY: 本线程只跑这个 run loop。
            unsafe { CFRunLoopRun() };
        })?;
    match ready_rx.recv() {
        Ok(true) => Ok(()),
        _ => anyhow::bail!("CGEventTapCreate failed (no Accessibility permission?)"),
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use crate::providers::plugins::switcher::KEYS;

    #[test]
    fn key_codes_line_up_with_labels() {
        // 浮层上写着「3」的那一格，按物理键 3 就该选中它（键码表和编号顺序一一对应、没有重复）。
        assert_eq!(KEY_CODES.len(), KEYS.len());
        let mut sorted = KEY_CODES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), KEYS.len());
        assert_eq!(key_index(0x14), Some(2)); // 3
        assert_eq!(key_index(0x1D), Some(9)); // 0
        assert_eq!(key_index(0x00), Some(10)); // A
        assert_eq!(key_index(0x06), Some(35)); // Z
        assert_eq!(key_index(ESCAPE), None);
    }

    #[test]
    fn modifier_round_trips_through_the_atomic() {
        set_modifier(Some(Modifier::RightCommand));
        assert_eq!(current_modifier(), Some(Modifier::RightCommand));
        set_modifier(None);
        assert_eq!(current_modifier(), None);
    }
}
