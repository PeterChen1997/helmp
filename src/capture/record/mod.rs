//! 区域录屏：对截图界面里框出的一块区域录 mp4（ScreenCaptureKit，见 [`sck`]）。
//!
//! 两个入口：截图工具栏切到「录屏」点「开始录制」（[`Entry::Toolbar`]），或「区域录屏」快捷键框选后松手即录
//! （[`Entry::Hotkey`]）。录制中：
//! - 选区外侧一圈红框（[`native::Kind::Frame`] 窗口，不接收鼠标），选区下方居中一条深色浮条：计时、声音状态、停止；
//! - 菜单栏上一个计时按钮，点一下停止；
//! - 再按一次区域录屏快捷键、按 Esc、点浮条上的停止都能停。
//!
//! 红框和浮条都是 Helmp 的窗口，录制时整个 Helmp 从画面里排除，录不进去。
//! 停止后 mp4 存到截图目录（`config.screenshot.save_dir`），弹出可点的提示：复制文件、在访达中显示。
//!
//! 声音：系统声音、麦克风两个开关记在配置里（截图工具栏、框选提示条、设置都改它）。
//! 麦克风没授权时这一次只录画面（加系统声音），并提示去系统设置打开。
//!
//! 写文件：先写到截图目录下本次独占的隐藏临时目录，写完再原子、不覆盖地移到最终文件名；失败只删这个临时目录。
//!
//! 开始阶段（等麦克风授权、等系统开流）也收停止事件，开流有时限；放弃后才到的开流结果由开流任务自己停掉清理。
//! 停止时停流请求在同一轮同步发出，停流回调和总时限归同一个有界任务，超时就收尾并释放 Recorder。
//!
//! 测试接缝：截图夹具（`HELMP_CAPTURE_FIXTURE`）下不真的录，开始 / 停止都立即成功，
//! 停止时写一个占位文件，好让自检走完「存好 → 提示」的整条路；`HELMP_RECORD_FAKE=hang-start` / `hang-stop`
//! 模拟系统的开流 / 停流回调一直不来。

mod mic;
mod native;
mod sck;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::geometry::{self, Rect};
use super::toast::{self, Placement, ToastAction};
use super::{log, offscreen};
use crate::i18n::{tr, trf};
use crate::providers::screenshot;

/// 红框画在选区外多远（pt）：框本身 2 pt，和选区之间留 1 pt，录出来的画面里一点红都没有。
const FRAME_OUTSET: f64 = 3.0;
const FRAME_WIDTH: f32 = 2.;
/// 浮条大小与离选区的距离（pt）。
const PILL_SIZE: (f64, f64) = (236.0, 36.0);
const PILL_GAP: f64 = 10.0;
/// 从请求停止起，等系统停流并写完 mp4 最多多久；超时按失败收尾（文件留着，但不当作存好了）。
const FINISH_TIMEOUT: Duration = Duration::from_secs(8);
/// 开流最多等多久（取可共享内容 + startCapture 回调）：超时按失败收尾，界面不会一直显示忙。
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// 退出 Helmp 时等录屏写完最多多久（同样从发出停止算起，含停流回调）。
const QUIT_TIMEOUT: Duration = Duration::from_secs(3);
use crate::style::RECORDING_RED as RED;

/// 从哪开始录的（埋点用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Toolbar,
    Hotkey,
}

impl Entry {
    fn name(self) -> &'static str {
        match self {
            Entry::Toolbar => "toolbar",
            Entry::Hotkey => "hotkey",
        }
    }
}

/// 怎么停的（埋点、日志用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopBy {
    Button,
    Hotkey,
    Esc,
    MenuBar,
    Quit,
    /// 系统把流停了（显示器断开、权限被收回……）。
    Error,
}

impl StopBy {
    fn name(self) -> &'static str {
        match self {
            StopBy::Button => "button",
            StopBy::Hotkey => "hotkey",
            StopBy::Esc => "esc",
            StopBy::MenuBar => "menubar",
            StopBy::Quit => "quit",
            StopBy::Error => "error",
        }
    }
}

/// 录不录声音。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audio {
    pub system: bool,
    pub microphone: bool,
}

/// 配置里记住的声音开关。
pub fn audio() -> Audio {
    let config = crate::config::get();
    Audio {
        system: config.screenshot.record_system_audio,
        microphone: config.screenshot.record_microphone,
    }
}

/// 截图工具栏 / 框选提示条上点了声音开关：翻转并记进配置（下次录屏沿用）。
pub fn toggle_audio(microphone: bool) {
    let result = crate::config::update(|config| {
        let shot = &mut config.screenshot;
        if microphone {
            shot.record_microphone = !shot.record_microphone;
        } else {
            shot.record_system_audio = !shot.record_system_audio;
        }
    });
    if let Err(err) = result {
        eprintln!("helmp: 保存录屏声音开关失败：{err:#}");
        crate::telemetry::report("recording.settings", &err);
    }
}

/// 要录的区域。
#[derive(Debug, Clone, Copy)]
pub struct Target {
    /// CGDirectDisplayID。
    pub display: u32,
    /// 所在屏的 frame（AppKit 全局坐标）。
    pub screen: Rect,
    /// 所在屏的可见区域（本屏坐标）。
    pub visible: Rect,
    /// 选区（本屏坐标）。
    pub rect: Rect,
    /// 像素 / 点。
    pub scale: f64,
}

impl Target {
    fn placement(&self) -> Placement {
        Placement {
            rect: self.rect,
            screen: self.screen,
            visible: self.visible,
        }
    }
}

enum Backend {
    Real(Rc<sck::Recorder>),
    /// 测试夹具：不真的录。
    Fake(Fake),
}

impl Backend {
    /// 同步发出停止请求（返回时请求已经发给系统），返回停流完成的信号。
    fn request_stop(&self) -> sck::StopDone {
        match self {
            Backend::Real(recorder) => recorder.request_stop(),
            Backend::Fake(fake) => fake.request_stop(),
        }
    }
}

/// 夹具里的录制：停止时写一个占位文件，和真录一样把「写完」投进事件 channel。
/// `HELMP_RECORD_FAKE=hang-start` / `hang-stop` 模拟系统的开流 / 停流回调一直不来。
struct Fake {
    file: PathBuf,
    events: async_channel::Sender<sck::Event>,
    done: (async_channel::Sender<Option<anyhow::Error>>, sck::StopDone),
    hang_stop: bool,
}

impl Fake {
    fn request_stop(&self) -> sck::StopDone {
        if !self.hang_stop {
            let event = match std::fs::write(&self.file, b"helmp fake recording") {
                Ok(()) => sck::Event::Finished,
                Err(err) => sck::Event::WriteFailed(format!("{}: {err}", self.file.display())),
            };
            let _ = self.done.0.try_send(None);
            let _ = self.events.try_send(event);
        }
        self.done.1.clone()
    }
}

/// 本次录制写到哪：截图目录下一个本次独占的隐藏目录（`create_dir` 原子建出，建成了就只有这次在用），
/// 录完再原子、不覆盖地移到最终文件名（[`Output::publish`]）。失败只删这个目录，碰不到别人的文件。
struct Output {
    dir: PathBuf,
    file: PathBuf,
    save_dir: PathBuf,
    name: String,
}

impl Output {
    fn create(save_dir: &Path, name: String, id: u64) -> Result<Self> {
        std::fs::create_dir_all(save_dir)
            .with_context(|| trf!("创建 {}", "Couldn't create {}", save_dir.display()))?;
        let mut n = 0u32;
        loop {
            let dir = save_dir.join(format!(".helmp-recording-{}-{id}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        file: dir.join("recording.mp4"),
                        dir,
                        save_dir: save_dir.to_path_buf(),
                        name,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
                Err(err) => {
                    return Err(err)
                        .with_context(|| trf!("创建 {}", "Couldn't create {}", dir.display()));
                }
            }
        }
    }

    /// 移到最终文件名：已经有同名文件（同一秒连录两次、别的程序刚好写了同名文件）就用「 2」「 3」……，
    /// 绝不覆盖。成功后删掉临时目录，返回最终路径；失败时文件留在临时目录里，错误里写着在哪。
    fn publish(&self) -> Result<PathBuf> {
        let (stem, ext) = self.name.rsplit_once('.').unwrap_or((&self.name, ""));
        for n in 1..1000 {
            let name = if n == 1 {
                self.name.clone()
            } else {
                format!("{stem} {n}.{ext}")
            };
            let to = self.save_dir.join(name);
            match rename_exclusive(&self.file, &to) {
                Ok(()) => {
                    self.discard();
                    return Ok(to);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => {
                    return Err(err).with_context(|| {
                        trf!(
                            "把 {} 移到 {}",
                            "Couldn't move {} to {}",
                            self.file.display(),
                            to.display()
                        )
                    });
                }
            }
        }
        anyhow::bail!(trf!(
            "截图目录里同名文件太多，录屏留在 {}",
            "Too many files with the same name; the recording is at {}",
            self.file.display()
        ))
    }

    /// 删掉这次录制自己的临时目录（只有这次写过它）。
    fn discard(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 原子改名；目标已经存在就报 `AlreadyExists`，不覆盖（`renamex_np` + `RENAME_EXCL`）。
fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: 两个都是以 NUL 结尾、在调用期间有效的路径。
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 开流结果的交接：开始流程等它；开始流程已经放弃（被停止、超时）后才到的结果原样交回，由送的一方清理
/// （停流、删文件），不会留下一条没人管的流。都在主线程上，不会两边同时动。
struct Handoff<T> {
    abandoned: std::cell::Cell<bool>,
    ready: (async_channel::Sender<T>, async_channel::Receiver<T>),
}

impl<T> Handoff<T> {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            abandoned: std::cell::Cell::new(false),
            ready: async_channel::bounded(1),
        })
    }

    /// 结果到了。等的一方已经放弃时交回给调用方清理。
    fn deliver(&self, value: T) -> Option<T> {
        if self.abandoned.get() {
            return Some(value);
        }
        self.ready.0.try_send(value).err().map(|err| err.into_inner())
    }

    /// 等结果。
    async fn wait(&self) -> T {
        match self.ready.1.recv().await {
            Ok(value) => value,
            // 发送端在自己身上，不会关；真关了就当一直没来（由时限收尾）。
            Err(_) => std::future::pending().await,
        }
    }

    /// 不等了。已经送到但还没取走的结果交回给调用方清理。
    fn abandon(&self) -> Option<T> {
        self.abandoned.set(true);
        self.ready.1.try_recv().ok()
    }
}

/// 开始阶段在等的事（麦克风授权、开流）的结局。
#[derive(Debug, PartialEq, Eq)]
enum Begin<T> {
    Ready(T),
    /// 等的时候要求停止了（Esc、快捷键、浮条、菜单栏）。
    Stopped(StopBy),
    TimedOut,
}

/// 等 `ready`，同时收停止事件、看时限：哪个先到算哪个（同时到时结果优先，留在 channel 里的停止由录制中的
/// [`watch`] 接着处理）。
async fn race_start<T>(
    ready: impl Future<Output = T>,
    stop: &async_channel::Receiver<StopBy>,
    deadline: impl Future<Output = ()>,
) -> Begin<T> {
    use futures_lite::future::or;
    let stopped = async {
        match stop.recv().await {
            Ok(by) => Begin::Stopped(by),
            Err(_) => std::future::pending().await,
        }
    };
    let ready = async { Begin::Ready(ready.await) };
    let timed_out = async {
        deadline.await;
        Begin::TimedOut
    };
    or(or(ready, stopped), timed_out).await
}

/// `work` 最多跑到 `deadline`：超时就连同它持有的东西一起丢掉，返回 `None`。
async fn within<F: Future>(work: F, deadline: impl Future<Output = ()>) -> Option<F::Output> {
    futures_lite::future::or(async { Some(work.await) }, async {
        deadline.await;
        None
    })
    .await
}

struct Active {
    id: u64,
    target: Target,
    entry: Entry,
    output: Output,
    started: Instant,
    backend: Backend,
    frame: AnyWindowHandle,
    pill: (AnyWindowHandle, Entity<Pill>),
    status: Option<native::StatusItem>,
    _esc: Option<native::EscMonitor>,
    /// 已经在停（停流请求已经发给系统，等 mp4 写完）：重复的停止忽略。
    stopping: Option<StopBy>,
    /// 写完 / 出错的事件：录制中由 [`watch`] 收，退出时 [`stop_for_quit`] 同步收。
    events: async_channel::Receiver<sck::Event>,
}

/// 正在开始（等麦克风授权、等系统开流）。
struct Starting {
    id: u64,
    /// 开始流程在收的停止事件（Esc 监听、浮条、菜单栏、快捷键都投到这里）。
    stop: async_channel::Sender<StopBy>,
    /// 浮条摆出来以后（自检往这里送按键）。
    pill: Option<(AnyWindowHandle, Entity<Pill>)>,
}

#[derive(Default)]
struct Recording {
    active: Option<Active>,
    starting: Option<Starting>,
    next_id: u64,
}

impl Global for Recording {}

fn state(cx: &mut App) -> &mut Recording {
    if !cx.has_global::<Recording>() {
        cx.set_global(Recording::default());
    }
    cx.global_mut::<Recording>()
}

/// 正在录（或正在开始 / 停止）。
pub fn busy(cx: &mut App) -> bool {
    let recording = state(cx);
    recording.starting.is_some() || recording.active.is_some()
}

/// 「12:05」「1:02:03」。
pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// 红框窗口的位置（本屏坐标）：选区往外扩 [`FRAME_OUTSET`]。
fn frame_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x - FRAME_OUTSET,
        rect.y - FRAME_OUTSET,
        rect.w + 2.0 * FRAME_OUTSET,
        rect.h + 2.0 * FRAME_OUTSET,
    )
}

/// 浮条的位置（本屏坐标）：选区下方居中；下面放不下放上面；上下都放不下（选区几乎整屏）就放在选区里靠下
/// （Helmp 的窗口不会被录进去）。横向始终留在可见区域里。
fn pill_rect(rect: Rect, visible: Rect) -> Rect {
    let (w, h) = PILL_SIZE;
    let x = (rect.x + rect.w / 2.0 - w / 2.0).clamp(visible.x, (visible.right() - w).max(visible.x));
    let below = rect.bottom() + FRAME_OUTSET + PILL_GAP;
    let above = rect.y - FRAME_OUTSET - PILL_GAP - h;
    let y = if below + h <= visible.bottom() {
        below
    } else if above >= visible.y {
        above
    } else {
        (rect.bottom() - PILL_GAP - h).clamp(visible.y, (visible.bottom() - h).max(visible.y))
    };
    Rect::new(x, y, w, h)
}

/// 录好的文件名：「Helmp 录屏 2026-11-17 15.04.05.mp4」。
fn file_name() -> String {
    let ts = screenshot::timestamp();
    trf!("Helmp 录屏 {ts}.mp4", "Helmp Recording {ts}.mp4")
}

fn output(id: u64) -> Result<Output> {
    let dir = screenshot::save_dir(crate::config::get().screenshot.save_dir.as_deref())?;
    Output::create(&dir, file_name(), id)
}

/// 开始录 `target`。已经在录时忽略。
pub fn start(target: Target, entry: Entry, cx: &mut App) {
    if busy(cx) {
        crate::trace::log("record: start ignored, already recording");
        return;
    }
    let recording = state(cx);
    recording.next_id += 1;
    let id = recording.next_id;
    let output = match output(id) {
        Ok(output) => output,
        Err(err) => {
            start_failed(err, cx);
            return;
        }
    };
    let fake = super::fixture().is_some();
    let fake_mode = if fake {
        std::env::var("HELMP_RECORD_FAKE").unwrap_or_default()
    } else {
        String::new()
    };
    let wanted = audio();
    // 停止事件从这一刻就收：开流完成前按 Esc、快捷键、浮条、菜单栏都不会丢，开始流程会放弃这次开流。
    let (stop_tx, stop_rx) = async_channel::unbounded::<StopBy>();
    // 自检在屏幕外跑：不监听真实键盘。
    let esc = (!offscreen()).then(|| native::EscMonitor::new(stop_tx.clone()));
    state(cx).starting = Some(Starting {
        id,
        stop: stop_tx.clone(),
        pill: None,
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let _awake = cx.background_executor().prevent_app_nap("开始录屏");
        // 麦克风：没问过就现在问（等用户回答，不设时限，但能被停止）；拒绝了就这一次不录麦克风，开录后提示去哪里打开。
        let mut audio = wanted;
        let mut mic_denied = false;
        if audio.microphone && !fake {
            let granted = match mic::access() {
                mic::Access::Granted => true,
                mic::Access::NotDetermined => {
                    match race_start(mic::request(), &stop_rx, std::future::pending()).await {
                        Begin::Ready(granted) => granted,
                        Begin::Stopped(by) => {
                            cx.update(|cx| {
                                end_start(id, None, &output, cx);
                                log(cx, format!("record cancelled {} while starting", by.name()));
                            });
                            return;
                        }
                        Begin::TimedOut => false,
                    }
                }
                mic::Access::Denied => false,
            };
            if !granted {
                audio.microphone = false;
                mic_denied = true;
            }
        }
        // 先摆好红框和浮条：开流时 Helmp 有窗口在屏幕上，才排除得掉。
        let windows = cx.update(|cx| open_windows(&target, audio, stop_tx.clone(), cx));
        let windows = match windows {
            Ok(windows) => windows,
            Err(err) => {
                cx.update(|cx| {
                    end_start(id, None, &output, cx);
                    start_failed(err, cx);
                });
                return;
            }
        };
        cx.update(|cx| {
            if let Some(starting) = state(cx).starting.as_mut().filter(|s| s.id == id) {
                starting.pill = Some(windows.1.clone());
            }
        });
        let (events_tx, events_rx) = async_channel::unbounded::<sck::Event>();
        // 开流单独跑：开始流程放弃后（停止、超时）它才返回的话，由它自己把流停掉、把文件删掉。
        let handoff = Handoff::<Result<Backend>>::new();
        {
            let handoff = handoff.clone();
            let file = output.file.clone();
            let dir = output.dir.clone();
            let target = target;
            cx.spawn(async move |cx: &mut AsyncApp| {
                let backend = if fake {
                    if fake_mode == "hang-start" {
                        std::future::pending::<()>().await;
                    }
                    Ok(Backend::Fake(Fake {
                        file,
                        events: events_tx,
                        done: async_channel::bounded(1),
                        hang_stop: fake_mode == "hang-stop",
                    }))
                } else {
                    let request = sck::Request {
                        display: target.display,
                        rect: target.rect,
                        scale: target.scale,
                        system_audio: audio.system,
                        microphone: audio.microphone,
                        path: &file,
                        must_exclude_self: true,
                    };
                    sck::start(request, events_tx)
                        .await
                        .map(|recorder| Backend::Real(Rc::new(recorder)))
                };
                if let Some(late) = handoff.deliver(backend) {
                    discard_late(late, dir, cx).await;
                }
            })
            .detach();
        }
        let deadline = cx.background_executor().timer(START_TIMEOUT);
        let begin = race_start(handoff.wait(), &stop_rx, deadline).await;
        cx.update(|cx| {
            let (frame, pill) = windows;
            let backend = match begin {
                Begin::Ready(Ok(backend)) => backend,
                Begin::Ready(Err(err)) => {
                    end_start(id, Some((frame, pill.0)), &output, cx);
                    start_failed(err, cx);
                    return;
                }
                other => {
                    // 放弃这次开流：已经送到的结果现在清理，之后才到的由开流任务自己清理。
                    if let Some(late) = handoff.abandon() {
                        let dir = output.dir.clone();
                        cx.spawn(async move |cx: &mut AsyncApp| discard_late(late, dir, cx).await)
                            .detach();
                    }
                    end_start(id, Some((frame, pill.0)), &output, cx);
                    match other {
                        Begin::Stopped(by) => {
                            log(cx, format!("record cancelled {} while starting", by.name()));
                        }
                        _ => start_failed(
                            anyhow::anyhow!(trf!(
                                "系统 {} 秒内没有开始录制",
                                "The system didn't start recording within {} s",
                                START_TIMEOUT.as_secs()
                            )),
                            cx,
                        ),
                    }
                    return;
                }
            };
            let active = Active {
                id,
                target,
                entry,
                output,
                started: Instant::now(),
                backend,
                frame,
                pill,
                // 自检在屏幕外跑：不往真实菜单栏上加东西。
                status: (!offscreen()).then(|| native::StatusItem::new(stop_tx.clone())).flatten(),
                _esc: esc,
                stopping: None,
                events: events_rx.clone(),
            };
            log(
                cx,
                format!(
                    "record start {} system={} mic={}",
                    entry.name(),
                    audio.system,
                    audio.microphone
                ),
            );
            crate::telemetry::recording_start(entry.name(), audio.system, audio.microphone);
            let recording = state(cx);
            recording.starting = None;
            recording.active = Some(active);
            if mic_denied {
                mic_denied_toast(&target, cx);
            }
            watch(id, stop_rx, events_rx, cx);
        });
    })
    .detach();
}

/// 开始阶段结束但没开成：撤下已摆的窗口，删掉这次的临时目录，不再算「正在开始」。
fn end_start(
    id: u64,
    windows: Option<(AnyWindowHandle, AnyWindowHandle)>,
    output: &Output,
    cx: &mut App,
) {
    if let Some((frame, pill)) = windows {
        remove(frame, cx);
        remove(pill, cx);
    }
    output.discard();
    let recording = state(cx);
    if recording.starting.as_ref().is_some_and(|s| s.id == id) {
        recording.starting = None;
    }
}

/// 开始流程放弃后才开成的流：停掉（同样有时限），删掉它写的临时目录。
async fn discard_late(late: Result<Backend>, dir: PathBuf, cx: &mut AsyncApp) {
    if let Ok(backend) = late {
        crate::trace::log("record: 开流结果迟到，停掉丢弃");
        let done = backend.request_stop();
        let deadline = cx.background_executor().timer(FINISH_TIMEOUT);
        let _ = within(done.recv(), deadline).await;
        drop(backend);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// 开录前出错：说出来（面板里）并上报。
fn start_failed(err: anyhow::Error, cx: &mut App) {
    super::fail_at(
        "recording.start",
        err.context(tr("开始录屏失败", "Couldn't start recording")),
        cx,
    );
}

/// 录制中的三件事：每秒刷新计时、收「停止」、收系统事件（写完 / 出错）。
fn watch(
    id: u64,
    stop_rx: async_channel::Receiver<StopBy>,
    events: async_channel::Receiver<sck::Event>,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(by) = stop_rx.recv().await {
            if !cx.update(|cx| is_current(id, cx)) {
                break;
            }
            cx.update(|cx| stop(by, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // 录制收尾后 Recorder（连同代理里的发送端）释放，channel 关掉，这里随之退出；迟到的事件不再处理。
        while let Ok(event) = events.recv().await {
            if !cx.update(|cx| is_current(id, cx)) {
                break;
            }
            cx.update(|cx| on_event(event, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let alive = cx.update(|cx| {
                let Some(active) = state(cx).active.as_ref().filter(|a| a.id == id) else {
                    return false;
                };
                let seconds = active.started.elapsed().as_secs();
                if let Some(status) = &active.status {
                    status.set_elapsed(seconds);
                }
                let pill = active.pill.1.clone();
                pill.update(cx, |pill, cx| {
                    if pill.seconds != seconds {
                        pill.seconds = seconds;
                        cx.notify();
                    }
                });
                true
            });
            if !alive {
                break;
            }
        }
    })
    .detach();
}

fn is_current(id: u64, cx: &mut App) -> bool {
    state(cx).active.as_ref().is_some_and(|active| active.id == id)
}

/// 停止录制（停止按钮、快捷键、Esc、菜单栏、退出）。mp4 写完后由 [`on_event`] 收尾。
pub fn stop(by: StopBy, cx: &mut App) {
    let recording = state(cx);
    if let Some(starting) = &recording.starting {
        // 还在开始：交给开始流程，它会放弃这次开流（见 [`start`]）。
        let _ = starting.stop.try_send(by);
        log(cx, format!("record stop {} while starting", by.name()));
        return;
    }
    let Some(active) = recording.active.as_mut() else {
        return;
    };
    if active.stopping.is_some() {
        return;
    }
    active.stopping = Some(by);
    // 和设置 stopping 在同一轮里把停流请求发给系统：之后谁看到 stopping（比如退出钩子），请求都已经发出去了。
    let done = active.backend.request_stop();
    let id = active.id;
    let pill = active.pill.1.clone();
    log(cx, format!("record stop {}", by.name()));
    pill.update(cx, |pill, cx| {
        pill.stopping = true;
        cx.notify();
    });
    // 停流回调和总时限归这一个任务：它只拿着停流信号，不持有 Recorder；时限一到就结束，Active（Recorder、流、代理）
    // 由 finish 释放。之后才到的回调、事件没人接，直接丢掉。只有收到写完（Finished）才算存好：
    // 超时的文件可能没封尾、打不开，按失败报出来，文件留给用户自己看。
    cx.spawn(async move |cx: &mut AsyncApp| {
        let asked = Instant::now();
        let deadline = cx.background_executor().timer(FINISH_TIMEOUT);
        match within(done.recv(), deadline).await {
            Some(Ok(Some(err))) => {
                // 流已经被系统停掉（随后会收到写完 / 出错）时也会到这里：只记下来。
                crate::trace::log(format!("record: stopCapture: {err:#}"));
            }
            Some(_) => {}
            None => crate::trace::log("record: stopCapture 回调超时"),
        }
        cx.background_executor()
            .timer(FINISH_TIMEOUT.saturating_sub(asked.elapsed()))
            .await;
        cx.update(|cx| {
            if is_current(id, cx) {
                finish(Err(finish_timeout()), true, cx);
            }
        });
    })
    .detach();
}

fn finish_timeout() -> anyhow::Error {
    anyhow::anyhow!(trf!(
        "停止录屏后 {} 秒仍没有写完，文件可能打不开",
        "The recording didn't finish {} s after stopping and may not play",
        FINISH_TIMEOUT.as_secs()
    ))
}

fn non_empty(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0)
}

fn on_event(event: sck::Event, cx: &mut App) {
    match event {
        sck::Event::Finished => finish(Ok(()), false, cx),
        // 由 finish 上报（recording.write）。
        sck::Event::WriteFailed(message) => finish(Err(anyhow::anyhow!(message)), false, cx),
        sck::Event::StreamStopped(message) => {
            let err = anyhow::anyhow!(message);
            eprintln!("helmp: 录屏的流被系统停止：{err:#}");
            crate::telemetry::report("recording.stream", &err);
            // 当成一次停止：已经录下的部分照常写完、存下来。
            stop(StopBy::Error, cx);
        }
    }
}

/// 收尾：撤下红框、浮条、菜单栏计时，释放 Recorder，记埋点；存好了移到最终文件名、弹提示，没存好大声说出来。
/// `keep_partial`：失败时有内容的文件也移到最终文件名留着（写完回调超时的半截文件，可能还能抢救），
/// 否则删掉这次的临时目录。
fn finish(written: Result<()>, keep_partial: bool, cx: &mut App) {
    let Some(active) = state(cx).active.take() else {
        return;
    };
    remove(active.frame, cx);
    remove(active.pill.0, cx);
    let seconds = active.started.elapsed().as_secs();
    let by = active.stopping.unwrap_or(StopBy::Error);
    crate::telemetry::recording_stop(by.name(), seconds);
    let placement = active.target.placement();
    let Active { output, .. } = active;
    let written = written.and_then(|()| {
        anyhow::ensure!(
            non_empty(&output.file),
            tr("录屏文件没有写出来", "The recording wasn't written")
        );
        Ok(())
    });
    let saved = match written {
        Ok(()) => output.publish(),
        Err(err) if keep_partial && non_empty(&output.file) => Err(match output.publish() {
            Ok(path) => err.context(trf!(
                "文件留在 {}",
                "The file is at {}",
                path.display()
            )),
            Err(publish) => err.context(format!("{publish:#}")),
        }),
        Err(err) => {
            output.discard();
            Err(err)
        }
    };
    match saved {
        Ok(path) => {
            log(cx, format!("record saved {}", path.display()));
            crate::telemetry::recording_save(seconds);
            saved_toast(&path, placement, cx);
        }
        Err(err) => {
            log(cx, format!("record error {err:#}"));
            super::fail_at(
                "recording.write",
                err.context(tr("录屏没有存下来", "The recording wasn't saved")),
                cx,
            );
        }
    }
}

fn saved_toast(path: &Path, at: Placement, cx: &mut App) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let copy_path = path.to_path_buf();
    let reveal_path = path.to_path_buf();
    toast::show_actions(
        &trf!("已保存 {name}", "Saved {name}"),
        "check",
        at,
        vec![
            ToastAction {
                id: "recording-copy",
                label: tr("复制文件", "Copy File"),
                run: Rc::new(move |cx| copy_file(&copy_path, cx)),
            },
            ToastAction {
                id: "recording-reveal",
                label: tr("在访达中显示", "Show in Finder"),
                run: Rc::new(move |cx| reveal(&reveal_path, cx)),
            },
        ],
        cx,
    );
}

/// 把 mp4 作为文件放进剪贴板（在访达、聊天软件里能直接粘贴）。
fn copy_file(path: &Path, cx: &mut App) {
    if crate::effects::dry_run() {
        log(cx, format!("[dry-run] copy file {}", path.display()));
        return;
    }
    match screenshot::pasteboard::write_file_url(&screenshot::pasteboard::general(), path) {
        Ok(()) => log(cx, format!("copy file {}", path.display())),
        Err(err) => super::fail_at("recording.copy", err, cx),
    }
}

fn reveal(path: &Path, cx: &mut App) {
    if crate::effects::dry_run() {
        log(cx, format!("[dry-run] reveal {}", path.display()));
        return;
    }
    let status = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .status();
    match status {
        Ok(status) if status.success() => log(cx, format!("reveal {}", path.display())),
        Ok(status) => super::fail_at(
            "recording.reveal",
            anyhow::anyhow!(trf!(
                "在访达中显示失败：{status}",
                "Couldn't show it in Finder: {status}"
            )),
            cx,
        ),
        Err(err) => super::fail_at("recording.reveal", anyhow::Error::new(err), cx),
    }
}

fn mic_denied_toast(target: &Target, cx: &mut App) {
    toast::show_actions(
        tr(
            "没有麦克风权限，这次只录画面和系统声音",
            "No microphone access. Recording without the microphone",
        ),
        "mic-off",
        target.placement(),
        vec![ToastAction {
            id: "recording-mic-settings",
            label: tr("前往授权", "Open Settings"),
            run: Rc::new(|_| {
                if let Err(err) = crate::provider::Action::open(mic::SETTINGS_URL).run() {
                    eprintln!("helmp: 打开麦克风设置失败：{err:#}");
                }
            }),
        }],
        cx,
    );
}

/// 退出 Helmp 时还在录：停下并等 mp4 写完（最多几秒），存好或把半截文件留下，不丢在临时目录里。
///
/// 和普通停止走同一个 [`stop`]（停流请求在那一轮同步发出；已经在停的，请求早就发过了），等的也是同一个信号：
/// 事件 channel 里的写完 / 写失败。退出时 GPUI 的任务不会再跑，所以这里在主线程上同步收。
pub fn stop_for_quit(cx: &mut App) {
    if let Some(starting) = &state(cx).starting {
        let _ = starting.stop.try_send(StopBy::Quit);
    }
    let Some(id) = state(cx).active.as_ref().map(|active| active.id) else {
        return;
    };
    stop(StopBy::Quit, cx);
    let Some(events) = state(cx)
        .active
        .as_ref()
        .filter(|active| active.id == id)
        .map(|active| active.events.clone())
    else {
        return;
    };
    // 系统的回调都在它自己的队列上，主线程这里同步等不会死锁。
    let deadline = Instant::now() + QUIT_TIMEOUT;
    let written = loop {
        match events.try_recv() {
            Ok(sck::Event::Finished) => break Ok(()),
            Ok(sck::Event::WriteFailed(message)) => break Err(anyhow::anyhow!(message)),
            Ok(sck::Event::StreamStopped(_)) => {}
            Err(_) if Instant::now() >= deadline => {
                crate::trace::log("record: 退出时等写完超时");
                break Err(anyhow::anyhow!(trf!(
                    "退出时录屏 {} 秒内没有写完，文件可能打不开",
                    "The recording didn't finish within {} s of quitting and may not play",
                    QUIT_TIMEOUT.as_secs()
                )));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    finish(written, true, cx);
}

/// 图形自检：模拟「点了停止、排队的任务还没跑就退出」，返回退出钩子花了多少毫秒。
pub fn self_test_quit_after_stop(cx: &mut App) -> u128 {
    let asked = Instant::now();
    stop(StopBy::Button, cx);
    stop_for_quit(cx);
    asked.elapsed().as_millis()
}

/// 图形自检（`record-real:<秒>`）：不开截图界面，真的录主屏左上角 `w×h` pt 到 `path`，录完返回。
/// 单测进程没有录屏权限，只能在已授权的 Helmp.app 里量录出来的分辨率和码率（用 ffprobe 看）。
pub async fn self_test_real(path: &Path, rect: Rect, secs: u64, cx: &mut AsyncApp) -> Result<()> {
    let (display, scale) = cx
        .update(|_| {
            let mtm = objc2::MainThreadMarker::new()?;
            let screen = objc2_app_kit::NSScreen::mainScreen(mtm)?;
            Some((objc2_core_graphics::CGMainDisplayID(), screen.backingScaleFactor()))
        })
        .context("没有主屏")?;
    let (events_tx, events_rx) = async_channel::unbounded();
    let request = sck::Request {
        display,
        rect,
        scale,
        system_audio: false,
        microphone: false,
        path,
        must_exclude_self: false,
    };
    let recorder = sck::start(request, events_tx).await?;
    cx.background_executor().timer(Duration::from_secs(secs)).await;
    if let Ok(Some(err)) = recorder.request_stop().recv().await {
        return Err(err);
    }
    match events_rx.recv().await? {
        sck::Event::Finished => Ok(()),
        other => anyhow::bail!("{other:?}"),
    }
}

fn remove(handle: AnyWindowHandle, cx: &mut App) {
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

// ======================= 窗口 =======================

/// 选区外的红框。
struct Frame;

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .border(px(FRAME_WIDTH))
            .border_color(rgb(RED))
    }
}

/// 选区下方的浮条：● 计时 | 声音状态 | 停止。
pub(super) struct Pill {
    seconds: u64,
    audio: Audio,
    stopping: bool,
    stop: async_channel::Sender<StopBy>,
    focus: FocusHandle,
}

impl Pill {
    pub(super) fn summary(&self) -> String {
        format!(
            "{} system={} mic={} stopping={}",
            clock(self.seconds),
            self.audio.system,
            self.audio.microphone,
            self.stopping
        )
    }
}

impl Render for Pill {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = |name: &str, on: bool, tip: &'static str| {
            div()
                .id(SharedString::from(format!("recording-{name}")))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .when(on, |d| d.bg(white().opacity(0.14)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                .child(
                    gpui_kit::component::Icon::empty()
                        .path(SharedString::from(format!("icons/{name}.svg")))
                        .text_color(if on { white() } else { white().opacity(0.45) })
                        .size(px(14.)),
                )
        };
        let (system, system_tip) = if self.audio.system {
            ("volume-2", tr("正在录系统声音", "Recording system audio"))
        } else {
            ("volume-x", tr("不录系统声音", "Not recording system audio"))
        };
        let (mic, mic_tip) = if self.audio.microphone {
            ("mic", tr("正在录麦克风", "Recording the microphone"))
        } else {
            ("mic-off", tr("不录麦克风", "Not recording the microphone"))
        };
        let stop = self.stop.clone();
        div()
            .id("recording-pill")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if event.keystroke.key == "escape" {
                    let _ = this.stop.try_send(StopBy::Esc);
                }
            }))
            .size_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(5.))
            .rounded(px(18.))
            .bg(rgba(0x1c1c1eeb))
            .border_1()
            .border_color(white().opacity(0.12))
            .text_color(white())
            .text_size(px(13.))
            .child(div().size(px(8.)).rounded_full().bg(rgb(RED)))
            .child(
                div()
                    .font_family("Menlo")
                    .child(clock(self.seconds)),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(white().opacity(0.2)))
            .child(status(system, self.audio.system, system_tip))
            .child(status(mic, self.audio.microphone, mic_tip))
            .child(div().flex_1())
            .child(
                div()
                    .id("recording-stop")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(13.))
                    .bg(rgb(RED))
                    .when(self.stopping, |d| d.opacity(0.6))
                    .when(!self.stopping, |d| {
                        d.cursor(CursorStyle::PointingHand)
                            .hover(|style| style.opacity(0.88))
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = stop.try_send(StopBy::Button);
                    })
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tr(
                            "停止录制（Esc）",
                            "Stop recording (Esc)",
                        ))
                        .build(window, cx)
                    })
                    .child(div().size(px(10.)).rounded(px(2.)).bg(white()))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.stopping {
                                tr("正在保存", "Saving")
                            } else {
                                tr("停止", "Stop")
                            }),
                    ),
            )
    }
}

fn window_options(frame: Rect) -> WindowOptions {
    WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(frame.w as f32), px(frame.h as f32)),
        ))),
        ..Default::default()
    }
}

fn open_windows(
    target: &Target,
    audio: Audio,
    stop: async_channel::Sender<StopBy>,
    cx: &mut App,
) -> Result<(AnyWindowHandle, (AnyWindowHandle, Entity<Pill>))> {
    let offscreen = offscreen();
    let frame_at = geometry::to_appkit(target.screen, frame_rect(target.rect));
    let frame = crate::settings::open_transparent_window(window_options(frame_at), cx, |_, cx| {
        cx.new(|_| Frame)
    })?;
    let _ = frame.update(cx, |_, window, _| {
        super::native::setup(window, super::native::Kind::Frame, frame_at, offscreen);
        super::native::present(window, false, offscreen);
    });
    let pill_at = geometry::to_appkit(target.screen, pill_rect(target.rect, target.visible));
    let mut view = None;
    let pill = crate::settings::open_transparent_window(window_options(pill_at), cx, |_, cx| {
        let entity = cx.new(|cx| Pill {
            seconds: 0,
            audio,
            stopping: false,
            stop,
            focus: cx.focus_handle(),
        });
        view = Some(entity.clone());
        entity
    });
    let pill = match pill {
        Ok(pill) => pill,
        Err(err) => {
            remove(frame, cx);
            return Err(err);
        }
    };
    let _ = pill.update(cx, |_, window, _| {
        super::native::setup(window, super::native::Kind::Pin, pill_at, offscreen);
        super::native::present(window, false, offscreen);
    });
    let view = view.context("录制浮条没有建出来")?;
    Ok((frame, (pill, view)))
}

/// 图形自检：录制中按键和鼠标送给浮条。
pub fn self_test_target(cx: &mut App) -> Option<AnyWindowHandle> {
    let recording = state(cx);
    let (handle, view) = match (&recording.active, &recording.starting) {
        (Some(active), _) => active.pill.clone(),
        // 开始阶段浮条一摆出来就能收 Esc。
        (None, Some(starting)) => starting.pill.clone()?,
        (None, None) => return None,
    };
    // 自检送的按键要落在浮条上（真实使用时浮条不抢焦点，Esc 靠全局监听）。
    let focus = view.read(cx).focus.clone();
    let _ = handle.update(cx, |_, window, cx| focus.focus(window, cx));
    Some(handle)
}

/// 图形自检：录制状态，一行。
pub fn debug_state(cx: &mut App) -> String {
    let recording = state(cx);
    if recording.starting.is_some() {
        return "starting".into();
    }
    let Some(active) = recording.active.as_ref() else {
        return "none".into();
    };
    let pill = active.pill.1.clone();
    let rect = active.target.rect;
    let head = format!(
        "{}({}) rect=({},{},{},{})",
        active.entry.name(),
        active.id,
        rect.x,
        rect.y,
        rect.w,
        rect.h
    );
    format!("{head} {}", pill.read(cx).summary())
}

#[cfg(test)]
mod tests {
    // gpui_kit::* 里也有一个 `test` 属性宏，经 `super::*` 引入后会遮住标准库的。
    use core::prelude::v1::test;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("helmp-record-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_appearing_under_the_final_name_mid_recording_is_never_touched() {
        // 录制期间别的程序（访达、同步工具、另一个实例）在最终文件名写了文件：开流 / 写入失败的清理
        // 不能删它，存好时也不能覆盖它。
        let dir = temp_dir("foreign");
        let name = "Helmp Recording 2026-11-29 10.00.00.mp4";
        let failed = Output::create(&dir, name.into(), 1).unwrap();
        std::fs::write(dir.join(name), b"someone else").unwrap();
        std::fs::write(&failed.file, b"half").unwrap();
        failed.discard();
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"someone else");
        assert!(!failed.dir.exists(), "失败只删本次的临时目录");

        let saved = Output::create(&dir, name.into(), 2).unwrap();
        std::fs::write(&saved.file, b"mine").unwrap();
        let path = saved.publish().unwrap();
        assert_eq!(path, dir.join("Helmp Recording 2026-11-29 10.00.00 2.mp4"));
        assert_eq!(std::fs::read(&path).unwrap(), b"mine");
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"someone else");
        // 截图目录里只剩两个 mp4，没有临时目录残留。
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left.len(), 2, "{left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_recording_gets_its_own_temp_dir() {
        // 两段录制（同一 id 重来、同一秒）不共用临时位置，否则一段的清理会删掉另一段。
        let dir = temp_dir("own");
        let a = Output::create(&dir, "a.mp4".into(), 7).unwrap();
        let b = Output::create(&dir, "a.mp4".into(), 7).unwrap();
        assert_ne!(a.dir, b.dir);
        std::fs::write(&b.file, b"b").unwrap();
        a.discard();
        assert!(b.file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn after(ms: u64) -> impl Future<Output = ()> {
        let (tx, rx) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = tx.try_send(());
        });
        async move {
            let _ = rx.recv().await;
        }
    }

    #[test]
    fn stopping_while_the_native_start_hangs_is_not_lost() {
        // 开流回调还没回来时按 Esc / 快捷键：开始流程立即放弃，不等开流完成。
        let (stop_tx, stop_rx) = async_channel::unbounded();
        stop_tx.try_send(StopBy::Esc).unwrap();
        let begin = futures_lite::future::block_on(race_start(
            std::future::pending::<()>(),
            &stop_rx,
            std::future::pending(),
        ));
        assert_eq!(begin, Begin::Stopped(StopBy::Esc));
    }

    #[test]
    fn a_native_start_that_never_calls_back_times_out() {
        // 系统的开流回调一直不来：到时限按失败收尾，不再一直显示忙。
        let (_stop_tx, stop_rx) = async_channel::unbounded::<StopBy>();
        let begin = futures_lite::future::block_on(race_start(
            std::future::pending::<()>(),
            &stop_rx,
            after(20),
        ));
        assert_eq!(begin, Begin::TimedOut);
    }

    #[test]
    fn a_start_result_arriving_after_cancel_goes_back_for_cleanup() {
        // 已取消的开流迟到成功：结果交回给开流任务停掉、删文件，而不是被丢下变成一条没人管的流。
        let handoff = Handoff::<&str>::new();
        assert_eq!(handoff.abandon(), None);
        assert_eq!(handoff.deliver("late stream"), Some("late stream"));
        // 结果先到、取消在后（同一轮里两边都就绪）：取消时把已送到的结果交出来清理。
        let handoff = Handoff::<&str>::new();
        assert_eq!(handoff.deliver("stream"), None);
        assert_eq!(handoff.abandon(), Some("stream"));
        // 正常情况：等的一方拿到结果。
        let handoff = Handoff::<&str>::new();
        assert_eq!(handoff.deliver("stream"), None);
        assert_eq!(futures_lite::future::block_on(handoff.wait()), "stream");
    }

    #[test]
    fn a_stop_that_never_calls_back_releases_what_it_holds_at_the_deadline() {
        // 停流回调一直不来：到时限等待方连同它持有的东西（Recorder、流、代理）一起释放，不无限挂着。
        let held = Rc::new(());
        let work = {
            let held = held.clone();
            async move {
                let _held = held;
                std::future::pending::<()>().await;
            }
        };
        let finished = futures_lite::future::block_on(within(work, after(20)));
        assert!(finished.is_none());
        assert_eq!(Rc::strong_count(&held), 1, "超时后旧的资源要放掉");
    }

    #[test]
    fn clock_reads_like_a_stopwatch() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(65), "01:05");
        assert_eq!(clock(3599), "59:59");
        assert_eq!(clock(3723), "1:02:03");
    }

    #[test]
    fn frame_sits_outside_the_recorded_area() {
        // 红框不能压进选区：录出来的画面里不该有一丝红边。
        let sel = Rect::new(100.0, 80.0, 400.0, 300.0);
        let frame = frame_rect(sel);
        let inner = Rect::new(
            frame.x + f64::from(FRAME_WIDTH),
            frame.y + f64::from(FRAME_WIDTH),
            frame.w - 2.0 * f64::from(FRAME_WIDTH),
            frame.h - 2.0 * f64::from(FRAME_WIDTH),
        );
        assert!(inner.x < sel.x && inner.y < sel.y);
        assert!(inner.right() > sel.right() && inner.bottom() > sel.bottom());
    }

    #[test]
    fn pill_goes_below_then_above_then_inside() {
        let visible = Rect::new(0.0, 25.0, 1512.0, 900.0);
        // 平常：选区下方居中，不压选区。
        let sel = Rect::new(300.0, 150.0, 700.0, 450.0);
        let pill = pill_rect(sel, visible);
        assert_eq!(pill.x + pill.w / 2.0, sel.x + sel.w / 2.0);
        assert!(pill.y > sel.bottom());
        // 选区贴着屏幕底部：放到上面。
        let low = Rect::new(300.0, 600.0, 700.0, 320.0);
        let pill = pill_rect(low, visible);
        assert!(pill.bottom() < low.y);
        // 选区几乎整屏：放在选区里靠下（Helmp 的窗口不会被录进去），且留在可见区域。
        let full = Rect::new(0.0, 25.0, 1512.0, 900.0);
        let pill = pill_rect(full, visible);
        assert!(pill.y >= visible.y && pill.bottom() <= visible.bottom());
        assert!(pill.bottom() <= full.bottom());
        // 选区在屏幕最左边：浮条不出屏。
        let left = Rect::new(0.0, 100.0, 60.0, 60.0);
        assert_eq!(pill_rect(left, visible).x, 0.0);
    }

    #[test]
    fn recordings_are_mp4_named_like_screenshots() {
        // 存进截图目录、和截图一样带时间，扩展名必须是 .mp4（访达、播放器按它认）。
        let name = file_name();
        assert!(name.ends_with(".mp4"), "{name}");
        assert!(name.starts_with("Helmp "), "{name}");
    }
}
