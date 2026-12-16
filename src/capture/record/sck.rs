//! ScreenCaptureKit 录屏（macOS 15+）：`SCStream` 只取一块屏上的选区，画面和声音的样本交给 `AVAssetWriter` 写 mp4
//! （H.264 High + AAC）；系统声音（`capturesAudio`）、麦克风（`captureMicrophone`）各一条音轨。
//!
//! 不用 `SCRecordingOutput`：它没有码率设置，实测 Retina 选区只给到约 0.3 Mbps，文字边缘糊成一片。
//! 这里按像素数算码率（[`video_bitrate`]），宽高按 Retina 实际像素（[`video_size`]）。
//!
//! Helmp 自己的窗口（选区外的红框、录制浮条）用 `SCContentFilter` 整个 App 排除，不会被录进去。
//!
//! 系统的回调都在 ScreenCaptureKit 自己的队列上：这里只把结果投进 channel，由 GPUI 前台任务处理。

use std::ffi::c_void;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context as _, Result, anyhow, bail};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, NSObject, NSObjectProtocol};
use objc2::{AnyThread as _, ClassType as _, DefinedClass as _, define_class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

use crate::capture::geometry::Rect;
use crate::i18n::{tr, trf};

#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {
    /// 画面样本附件里帧状态（`SCFrameStatus`）的键。
    static SCStreamFrameInfoStatus: &'static NSString;
}

// AVFormatIDKey 这些音频设置键在 AVFAudio 里。
#[link(name = "AVFAudio", kind = "framework")]
unsafe extern "C" {}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVFileTypeMPEG4: &'static NSString;
    static AVMediaTypeVideo: &'static NSString;
    static AVMediaTypeAudio: &'static NSString;
    static AVVideoCodecKey: &'static NSString;
    static AVVideoCodecTypeH264: &'static NSString;
    static AVVideoWidthKey: &'static NSString;
    static AVVideoHeightKey: &'static NSString;
    static AVVideoCompressionPropertiesKey: &'static NSString;
    static AVVideoAverageBitRateKey: &'static NSString;
    static AVVideoProfileLevelKey: &'static NSString;
    static AVVideoProfileLevelH264HighAutoLevel: &'static NSString;
    static AVVideoExpectedSourceFrameRateKey: &'static NSString;
    static AVVideoMaxKeyFrameIntervalDurationKey: &'static NSString;
    static AVFormatIDKey: &'static NSString;
    static AVSampleRateKey: &'static NSString;
    static AVNumberOfChannelsKey: &'static NSString;
    static AVEncoderBitRateKey: &'static NSString;
}

/// `CMSampleBufferRef` 指向的不透明结构（编码与头文件一致，`msg_send!` 的参数检查才对得上）。
#[repr(C)]
pub struct OpaqueSampleBuffer {
    _private: [u8; 0],
}

// SAFETY: 与 CoreMedia 头文件里 `struct opaqueCMSampleBuffer` 的编码一致。
unsafe impl RefEncode for OpaqueSampleBuffer {
    const ENCODING_REF: Encoding =
        Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}

/// CoreMedia 的 `CMTime`。
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: 布局与头文件一致（`{?=qiIq}`）。
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferIsValid(buffer: *mut OpaqueSampleBuffer) -> u8;
    fn CMSampleBufferDataIsReady(buffer: *mut OpaqueSampleBuffer) -> u8;
    fn CMSampleBufferGetPresentationTimeStamp(buffer: *mut OpaqueSampleBuffer) -> CMTime;
    fn CMSampleBufferGetSampleAttachmentsArray(
        buffer: *mut OpaqueSampleBuffer,
        create_if_necessary: u8,
    ) -> *const c_void;
}

/// `SCStreamOutputType`。
const OUTPUT_SCREEN: isize = 0;
const OUTPUT_AUDIO: isize = 1;
const OUTPUT_MICROPHONE: isize = 2;
/// `SCFrameStatusComplete`：这一帧有新画面（空闲帧没有像素，不写）。
const FRAME_COMPLETE: isize = 0;
/// `AVAssetWriterStatus`。
const WRITER_WRITING: isize = 1;
const WRITER_COMPLETED: isize = 2;
/// `kAudioFormatMPEG4AAC`（'aac '）。
const AUDIO_FORMAT_AAC: u32 = 0x6161_6320;
/// 码率按这个帧率估：ScreenCaptureKit 默认最高每秒 60 帧，画面不动时帧更少，实际码率随之降下来。
const FRAME_RATE: u32 = 60;
/// 告诉编码器的预期帧率。屏幕画面大多数时候是静止的，按 60 帧提示的话编码器把码率摊薄到每一帧，
/// 关键帧（静止时观众一直看着的那一帧）分到的位很少。实测同一块文字区域：提示 60 时关键帧 72 KB，
/// 提示 15 时 109 KB、文字明显更锐，平均码率反而略低（1.46 → 1.28 Mbps）。
const EXPECTED_FRAME_RATE: u32 = 15;

/// 录制中系统报来的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// mp4 写完了（停止后）。
    Finished,
    /// 写文件失败（磁盘满、目录没了……）。
    WriteFailed(String),
    /// 流被系统停掉（显示器拔掉、权限被收回……）。
    StreamStopped(String),
}

/// 要录的东西。
pub struct Request<'a> {
    /// CGDirectDisplayID。
    pub display: u32,
    /// 选区（这块屏的点坐标，原点在左上）。
    pub rect: Rect,
    /// 像素 / 点。
    pub scale: f64,
    pub system_audio: bool,
    pub microphone: bool,
    pub path: &'a Path,
    /// 排除不掉 Helmp 自己时拒绝开录。App 里总是 true（红框、浮条必须录不进去）；
    /// 只有不开窗口的真录测试关掉它。
    pub must_exclude_self: bool,
}

/// 正在录的流。drop 不会停止录制，要调 [`Recorder::request_stop`]。
pub struct Recorder {
    stream: Retained<AnyObject>,
    delegate: Retained<Delegate>,
    _queue: dispatch2::DispatchRetained<DispatchQueue>,
}

/// 视频的像素尺寸：按 Retina 倍数换算，取偶数（H.264 要求宽高是偶数），至少 2。
pub fn video_size(rect: Rect, scale: f64) -> (usize, usize) {
    let even = |points: f64| {
        let pixels = (points * scale).round().max(2.0) as usize;
        pixels - pixels % 2
    };
    (even(rect.w), even(rect.h))
}

/// 视频平均码率（bit/s）。屏幕内容多是文字和细线，按每像素每帧 0.1 bit 估
/// （Retina 上 800×500 pt 的选区 = 1600×1000 px ≈ 9.6 Mbps）；
/// 至少 4 Mbps（小选区里的字也要清楚），至多 60 Mbps（整块 5K 屏也不至于写爆磁盘）。
pub fn video_bitrate(width: usize, height: usize, fps: u32) -> u32 {
    const MIN: f64 = 4_000_000.0;
    const MAX: f64 = 60_000_000.0;
    let bits = width as f64 * height as f64 * f64::from(fps) * 0.1;
    bits.clamp(MIN, MAX) as u32
}

/// 开始录制。`events` 收录制中的事件（写完、出错）。
pub async fn start(request: Request<'_>, events: async_channel::Sender<Event>) -> Result<Recorder> {
    let content = shareable_content().await?;
    // SAFETY: 下面的消息都是 ScreenCaptureKit / Foundation 公开的接口，参数类型与头文件一致；
    // 拿到的对象都由 Retained 持有。
    unsafe {
        let display = find_display(&content, request.display)?;
        let own = own_application(&content);
        // 红框和浮条开流前已经摆好，Helmp 应该在列表里。找不到就不录：浮条可能放在选区里（选区几乎整屏时），
        // 不排除就会录进画面。
        let excluded = match &own {
            Some(app) => NSArray::from_slice(&[&**app]),
            None if !request.must_exclude_self => NSArray::new(),
            None => bail!(tr(
                "没能把 Helmp 自己的窗口从录制画面里排除，为免录进红框和浮条，这次不录",
                "Couldn't exclude Helmp's own windows from the recording, so it didn't start"
            )),
        };
        let no_windows: Retained<NSArray<AnyObject>> = NSArray::new();
        let filter: Allocated<AnyObject> = msg_send![class(c"SCContentFilter")?, alloc];
        let filter: Option<Retained<AnyObject>> = msg_send![
            filter,
            initWithDisplay: &*display,
            excludingApplications: &*excluded,
            exceptingWindows: &*no_windows
        ];
        let filter = filter.context("SCContentFilter init")?;

        let config: Retained<AnyObject> = msg_send![class(c"SCStreamConfiguration")?, new];
        let (width, height) = video_size(request.rect, request.scale);
        let rect = request.rect;
        let source = CGRect::new(CGPoint::new(rect.x, rect.y), CGSize::new(rect.w, rect.h));
        let _: () = msg_send![&*config, setWidth: width];
        let _: () = msg_send![&*config, setHeight: height];
        let _: () = msg_send![&*config, setSourceRect: source];
        let _: () = msg_send![&*config, setShowsCursor: Bool::YES];
        let _: () = msg_send![&*config, setCapturesAudio: Bool::new(request.system_audio)];
        // 不录 Helmp 自己的声音（提示音之类）。
        let _: () = msg_send![&*config, setExcludesCurrentProcessAudio: Bool::YES];
        if request.microphone {
            let supported: Bool =
                msg_send![&*config, respondsToSelector: sel!(setCaptureMicrophone:)];
            if !supported.as_bool() {
                bail!(tr(
                    "这个 macOS 版本不支持录麦克风",
                    "This version of macOS can't record the microphone"
                ));
            }
            let _: () = msg_send![&*config, setCaptureMicrophone: Bool::YES];
        }

        let writer = Writer::create(
            request.path,
            (width, height),
            request.system_audio,
            request.microphone,
        )?;
        let delegate = Delegate::new(events, writer);
        let started = start_stream(&filter, &config, &delegate, &request).await;
        if started.is_err() {
            // 没开成：丢掉写了一半的文件头，免得 writer 带着 Writing 状态被释放。
            delegate.cancel_writing();
        }
        let (stream, queue) = started?;
        Ok(Recorder {
            stream,
            delegate,
            _queue: queue,
        })
    }
}

/// 建流、挂上画面 / 声音输出并开流。
///
/// # Safety
/// `filter`、`config` 是 SCContentFilter、SCStreamConfiguration。
async unsafe fn start_stream(
    filter: &AnyObject,
    config: &AnyObject,
    delegate: &Delegate,
    request: &Request<'_>,
) -> Result<(Retained<AnyObject>, dispatch2::DispatchRetained<DispatchQueue>)> {
    // SAFETY: ScreenCaptureKit 公开接口，参数类型与头文件一致。
    unsafe {
        let stream: Allocated<AnyObject> = msg_send![class(c"SCStream")?, alloc];
        let stream: Option<Retained<AnyObject>> = msg_send![
            stream,
            initWithFilter: filter,
            configuration: config,
            delegate: delegate
        ];
        let stream = stream.context("SCStream init")?;
        // 画面、系统声音、麦克风都投到同一条串行队列：写文件的状态只在这条队列和停止回调里改，有锁兜底。
        let queue = DispatchQueue::new("dev.helmp.recording", None);
        let kinds = [
            Some(OUTPUT_SCREEN),
            request.system_audio.then_some(OUTPUT_AUDIO),
            request.microphone.then_some(OUTPUT_MICROPHONE),
        ];
        for kind in kinds.into_iter().flatten() {
            let added: Result<(), Retained<NSError>> = msg_send![
                &*stream,
                addStreamOutput: delegate,
                type: kind,
                sampleHandlerQueue: &*queue,
                error: _
            ];
            added.map_err(|err| describe("addStreamOutput", &err))?;
        }

        let (sender, receiver) = async_channel::bounded(1);
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = sender.try_send(error.as_ref().map(|err| describe("startCapture", err)));
        });
        let _: () = msg_send![&*stream, startCaptureWithCompletionHandler: &*done];
        if let Some(err) = receiver.recv().await.context("startCapture 没有回调")? {
            return Err(err);
        }
        Ok((stream, queue))
    }
}

/// 停流的完成信号：系统回调 `stopCapture` 后收到一次（`Some` 是出错）。
pub type StopDone = async_channel::Receiver<Option<anyhow::Error>>;

impl Recorder {
    /// 同步发出停止请求：返回时 `stopCaptureWithCompletionHandler:` 已经调过了，不依赖之后哪个任务再跑。
    /// 返回停流完成的信号；mp4 写完时 `events` 收到 [`Event::Finished`]（或 [`Event::WriteFailed`]）。
    /// 流已经被系统停掉时信号里是错误，调用方记一下即可。
    pub fn request_stop(&self) -> StopDone {
        let (sender, receiver) = async_channel::bounded(1);
        let delegate = self.delegate.clone();
        let done = RcBlock::new(move |error: *mut NSError| {
            // 流停了（或早就被系统停掉）：把已经录下的写完。
            delegate.finish_writing();
            // SAFETY: 回调期间 error 有效。
            let _ = sender.try_send(unsafe { error.as_ref() }.map(|err| describe("stopCapture", err)));
        });
        // SAFETY: 公开接口，block 签名与头文件一致（可空的 NSError）。
        unsafe {
            let _: () = msg_send![&*self.stream, stopCaptureWithCompletionHandler: &*done];
        }
        receiver
    }
}

fn class(name: &std::ffi::CStr) -> Result<&'static AnyClass> {
    AnyClass::get(name).with_context(|| {
        trf!(
            "系统里没有 {}（区域录屏需要 macOS 15 或更新）",
            "{} is missing (screen recording needs macOS 15 or later)",
            name.to_string_lossy()
        )
    })
}

fn describe(place: &str, err: &NSError) -> anyhow::Error {
    anyhow!(
        "{place}: {} ({} {})",
        err.localizedDescription(),
        err.domain(),
        err.code()
    )
}

async fn shareable_content() -> Result<Retained<AnyObject>> {
    let (sender, receiver) = async_channel::bounded(1);
    let done = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
        // SAFETY: 回调期间参数有效；content 要留着用，retain 一份。
        let result = unsafe {
            match (Retained::retain(content), error.as_ref()) {
                (Some(content), _) => Ok(content),
                (None, Some(err)) => Err(describe("SCShareableContent", err)),
                (None, None) => Err(anyhow!("SCShareableContent: 没有结果")),
            }
        };
        let _ = sender.try_send(result);
    });
    // SAFETY: 公开的类方法；block 的两个参数都可空，与头文件一致。
    unsafe {
        let _: () = msg_send![
            class(c"SCShareableContent")?,
            getShareableContentExcludingDesktopWindows: Bool::NO,
            onScreenWindowsOnly: Bool::YES,
            completionHandler: &*done
        ];
    }
    receiver
        .recv()
        .await
        .context("SCShareableContent 没有回调")?
}

/// # Safety
/// `content` 是 SCShareableContent。
unsafe fn find_display(content: &AnyObject, id: u32) -> Result<Retained<AnyObject>> {
    // SAFETY: 由调用方保证类型；displays 是 NSArray<SCDisplay>。
    let displays: Retained<NSArray<AnyObject>> = unsafe { msg_send![content, displays] };
    displays
        .iter()
        .find(|display| {
            // SAFETY: SCDisplay.displayID 是 CGDirectDisplayID（uint32_t）。
            let display_id: u32 = unsafe { msg_send![&**display, displayID] };
            display_id == id
        })
        .with_context(|| {
            trf!(
                "找不到要录的显示器（{}），可能刚刚断开了",
                "Couldn't find the display to record ({}); it may have been disconnected",
                id
            )
        })
}

/// # Safety
/// `content` 是 SCShareableContent。
unsafe fn own_application(content: &AnyObject) -> Option<Retained<AnyObject>> {
    let pid = std::process::id() as i32;
    // SAFETY: applications 是 NSArray<SCRunningApplication>，processID 是 pid_t。
    let apps: Retained<NSArray<AnyObject>> = unsafe { msg_send![content, applications] };
    apps.iter().find(|app| {
        // SAFETY: 同上。
        let app_pid: i32 = unsafe { msg_send![&**app, processID] };
        app_pid == pid
    })
}

/// 往 mp4 里写样本的 `AVAssetWriter` 和它的各条轨道。
struct Writer {
    writer: Retained<AnyObject>,
    video: Retained<AnyObject>,
    audio: Option<Retained<AnyObject>>,
    microphone: Option<Retained<AnyObject>>,
    /// 收到第一帧画面、开了时间线（之前到的声音丢掉，免得开头一段只有声音没画面）。
    started: bool,
    /// 已经开始收尾（或写坏了）：之后到的样本都不要了，收尾只做一次。
    done: bool,
    /// 编码跟不上丢掉的样本数（收尾时写进日志）。
    dropped: u64,
}

impl Writer {
    /// 建好文件和轨道并 `startWriting`；时间线等第一帧画面到了再开（[`Writer::append`]）。
    fn create(path: &Path, (width, height): (usize, usize), audio: bool, microphone: bool) -> Result<Self> {
        // SAFETY: AVFoundation 公开接口，参数类型与头文件一致；常量是框架导出的 NSString。
        unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let writer: Result<Retained<AnyObject>, Retained<NSError>> = msg_send![
                class(c"AVAssetWriter")?,
                assetWriterWithURL: &*url,
                fileType: AVFileTypeMPEG4,
                error: _
            ];
            let writer = writer.map_err(|err| describe("AVAssetWriter", &err))?;

            let number = |n: f64| NSNumber::new_f64(n);
            let compression = dictionary(&[
                (AVVideoAverageBitRateKey, &*NSNumber::new_u32(video_bitrate(width, height, FRAME_RATE))),
                (AVVideoProfileLevelKey, AVVideoProfileLevelH264HighAutoLevel),
                (AVVideoExpectedSourceFrameRateKey, &*NSNumber::new_u32(EXPECTED_FRAME_RATE)),
                // 每 2 秒一个关键帧：拖进度条、剪辑时不用从很远处解起。
                (AVVideoMaxKeyFrameIntervalDurationKey, &*number(2.0)),
            ]);
            let video_settings = dictionary(&[
                (AVVideoCodecKey, AVVideoCodecTypeH264),
                (AVVideoWidthKey, &*NSNumber::new_usize(width)),
                (AVVideoHeightKey, &*NSNumber::new_usize(height)),
                (AVVideoCompressionPropertiesKey, &*compression),
            ]);
            let video = input(&writer, AVMediaTypeVideo, &video_settings)?;
            // 系统声音按流的默认格式（48 kHz 双声道），麦克风多是单声道人声。
            let aac = |channels: u32, bitrate: u32| {
                dictionary(&[
                    (AVFormatIDKey, &*NSNumber::new_u32(AUDIO_FORMAT_AAC)),
                    (AVSampleRateKey, &*number(48_000.0)),
                    (AVNumberOfChannelsKey, &*NSNumber::new_u32(channels)),
                    (AVEncoderBitRateKey, &*NSNumber::new_u32(bitrate)),
                ])
            };
            let audio = match audio {
                true => Some(input(&writer, AVMediaTypeAudio, &aac(2, 128_000))?),
                false => None,
            };
            let microphone = match microphone {
                true => Some(input(&writer, AVMediaTypeAudio, &aac(1, 96_000))?),
                false => None,
            };
            let started: Bool = msg_send![&*writer, startWriting];
            if !started.as_bool() {
                bail!(writer_error("startWriting", &writer));
            }
            Ok(Self {
                writer,
                video,
                audio,
                microphone,
                started: false,
                done: false,
                dropped: 0,
            })
        }
    }

    /// 写一个样本；写坏了返回错误（只返回一次，之后什么都不写）。
    ///
    /// # Safety
    /// `buffer` 是这次回调里有效的 CMSampleBuffer，`kind` 是它的 `SCStreamOutputType`。
    unsafe fn append(&mut self, buffer: *mut OpaqueSampleBuffer, kind: isize) -> Option<String> {
        // SAFETY: 由调用方保证 buffer 有效。
        let ready = unsafe {
            CMSampleBufferIsValid(buffer) != 0 && CMSampleBufferDataIsReady(buffer) != 0
        };
        if self.done || !ready {
            return None;
        }
        let input = match kind {
            OUTPUT_SCREEN => {
                // SAFETY: 同上。
                if !unsafe { frame_complete(buffer) } {
                    return None;
                }
                if !self.started {
                    // SAFETY: 同上；writer 已在 Writing 状态（create 里 startWriting 过）。
                    unsafe {
                        let at = CMSampleBufferGetPresentationTimeStamp(buffer);
                        let _: () = msg_send![&*self.writer, startSessionAtSourceTime: at];
                    }
                    self.started = true;
                }
                &self.video
            }
            OUTPUT_AUDIO if self.started => self.audio.as_ref()?,
            OUTPUT_MICROPHONE if self.started => self.microphone.as_ref()?,
            _ => return None,
        };
        // SAFETY: AVAssetWriterInput 公开接口；buffer 由调用方保证有效。
        unsafe {
            let ready: Bool = msg_send![&**input, isReadyForMoreMediaData];
            // 编码跟不上时丢这一个样本（实时录制，不能把系统的队列堵住）。
            if !ready.as_bool() {
                self.dropped += 1;
                return None;
            }
            let ok: Bool = msg_send![&**input, appendSampleBuffer: buffer];
            let status: isize = msg_send![&*self.writer, status];
            if ok.as_bool() || status == WRITER_WRITING {
                return None;
            }
        }
        self.done = true;
        Some(writer_error("appendSampleBuffer", &self.writer).to_string())
    }

    fn cancel(&mut self) {
        if !self.done {
            self.done = true;
            // SAFETY: AVAssetWriter 公开接口。
            let _: () = unsafe { msg_send![&*self.writer, cancelWriting] };
        }
    }

    /// 收尾：封好 mp4 后往 `events` 发 [`Event::Finished`]（或 [`Event::WriteFailed`]）。只做一次。
    fn finish(&mut self, events: &async_channel::Sender<Event>) {
        if self.done {
            return;
        }
        self.done = true;
        if self.dropped > 0 {
            eprintln!("helmp: 录屏编码跟不上，丢了 {} 个样本", self.dropped);
        }
        // SAFETY: AVAssetWriter / AVAssetWriterInput 公开接口；block 无参数，与头文件一致。
        unsafe {
            if !self.started {
                let _: () = msg_send![&*self.writer, cancelWriting];
                let _ = events.try_send(Event::WriteFailed(
                    tr("还没录到画面就停止了", "Stopped before any frame was recorded").into(),
                ));
                return;
            }
            for input in [Some(&self.video), self.audio.as_ref(), self.microphone.as_ref()]
                .into_iter()
                .flatten()
            {
                let _: () = msg_send![&**input, markAsFinished];
            }
            let writer = self.writer.clone();
            let events = events.clone();
            let done = RcBlock::new(move || {
                let status: isize = msg_send![&*writer, status];
                let event = match status {
                    WRITER_COMPLETED => Event::Finished,
                    _ => Event::WriteFailed(writer_error("finishWriting", &writer).to_string()),
                };
                let _ = events.try_send(event);
            });
            let _: () = msg_send![&*self.writer, finishWritingWithCompletionHandler: &*done];
        }
    }
}

/// 建一条轨道并加进 writer（实时录制：样本来了就要收）。
///
/// # Safety
/// `writer` 是 AVAssetWriter，`settings` 是这类轨道的 outputSettings。
unsafe fn input(
    writer: &AnyObject,
    media: &NSString,
    settings: &NSDictionary<NSString, AnyObject>,
) -> Result<Retained<AnyObject>> {
    // SAFETY: AVFoundation 公开接口，由调用方保证参数类型。
    unsafe {
        let input: Option<Retained<AnyObject>> = msg_send![
            class(c"AVAssetWriterInput")?,
            assetWriterInputWithMediaType: media,
            outputSettings: settings
        ];
        let input = input.context("AVAssetWriterInput")?;
        let _: () = msg_send![&*input, setExpectsMediaDataInRealTime: Bool::YES];
        let can: Bool = msg_send![writer, canAddInput: &*input];
        if !can.as_bool() {
            bail!("AVAssetWriter canAddInput: NO ({media})");
        }
        let _: () = msg_send![writer, addInput: &*input];
        Ok(input)
    }
}

fn dictionary(entries: &[(&NSString, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<&NSString> = entries.iter().map(|(key, _)| *key).collect();
    let values: Vec<&AnyObject> = entries.iter().map(|(_, value)| *value).collect();
    NSDictionary::from_slices(&keys, &values)
}

/// writer 的错误（没有就只说在哪一步）。
fn writer_error(place: &str, writer: &AnyObject) -> anyhow::Error {
    // SAFETY: AVAssetWriter.error 是可空的 NSError。
    let error: Option<Retained<NSError>> = unsafe { msg_send![writer, error] };
    match error {
        Some(err) => describe(place, &err),
        None => anyhow!("{place}: AVAssetWriter 失败"),
    }
}

/// 画面样本是不是完整的一帧（空闲帧、空白帧不写）。
///
/// # Safety
/// `buffer` 是有效的 CMSampleBuffer。
unsafe fn frame_complete(buffer: *mut OpaqueSampleBuffer) -> bool {
    // SAFETY: 附件数组是 CFArray<CFDictionary>，与 NSArray<NSDictionary> 免费桥接；Get 规则，不用释放。
    unsafe {
        let array = CMSampleBufferGetSampleAttachmentsArray(buffer, 0)
            .cast::<NSArray<NSDictionary<NSString, AnyObject>>>();
        let Some(info) = array.as_ref().and_then(|array| array.firstObject()) else {
            return false;
        };
        let Some(status) = info.objectForKey(SCStreamFrameInfoStatus) else {
            return false;
        };
        let status: isize = msg_send![&*status, integerValue];
        status == FRAME_COMPLETE
    }
}

struct Ivars {
    events: async_channel::Sender<Event>,
    writer: Mutex<Writer>,
}

define_class!(
    // SAFETY: NSObject 没有子类化要求；Delegate 没有实现 Drop。
    #[unsafe(super = NSObject)]
    #[ivars = Ivars]
    struct Delegate;

    impl Delegate {
        // SAFETY: 签名与 SCStreamOutput 一致（CMSampleBufferRef、SCStreamOutputType = NSInteger）。
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &AnyObject, buffer: *mut OpaqueSampleBuffer, kind: isize) {
            let mut writer = self.ivars().writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            // SAFETY: 系统保证回调期间 buffer 有效，kind 就是它的类型。
            if let Some(message) = unsafe { writer.append(buffer, kind) } {
                let _ = self.ivars().events.try_send(Event::WriteFailed(message));
            }
        }

        // SAFETY: 签名与 SCStreamDelegate 一致。
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &AnyObject, error: &NSError) {
            let message = describe("SCStream", error).to_string();
            let _ = self.ivars().events.try_send(Event::StreamStopped(message));
            // 已经录下的部分照常写完。
            self.finish_writing();
        }
    }

    // SAFETY: NSObjectProtocol 没有额外安全要求。
    unsafe impl NSObjectProtocol for Delegate {}
);

impl Delegate {
    fn new(events: async_channel::Sender<Event>, writer: Writer) -> Retained<Self> {
        declare_protocols();
        let this = Self::alloc().set_ivars(Ivars {
            events,
            writer: Mutex::new(writer),
        });
        // SAFETY: NSObject 的 init。
        unsafe { msg_send![super(this), init] }
    }

    /// 不要这个文件了（开流失败）。
    fn cancel_writing(&self) {
        let mut writer = self.ivars().writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        writer.cancel();
    }

    /// 封好 mp4（重复调用无害）。
    fn finish_writing(&self) {
        let mut writer = self.ivars().writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        writer.finish(&self.ivars().events);
    }
}

/// 让 `conformsToProtocol:` 也认这两个协议（ScreenCaptureKit 只按方法名回调，这里是保险）。
fn declare_protocols() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let class = Delegate::class();
        for name in [c"SCStreamDelegate", c"SCStreamOutput"] {
            if let Some(protocol) = AnyProtocol::get(name) {
                // SAFETY: 类已注册；只是追加协议声明，不改方法。
                unsafe {
                    objc2::ffi::class_addProtocol(
                        std::ptr::from_ref(class).cast_mut(),
                        protocol,
                    );
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真的录 3 秒主屏左上角 400×300 pt，看 mp4 写没写出来。要录屏权限、屏幕不能锁着，所以默认不跑：
    /// `HELMP_RECORD_TEST_OUT=/tmp/a.mp4 cargo test --release real_recording -- --ignored`，
    /// 再用 `ffprobe` / QuickTime 看尺寸和时长。
    #[test]
    #[ignore = "真的录屏：要录屏权限、屏幕解锁"]
    fn real_recording_writes_an_mp4() {
        let out = std::env::var("HELMP_RECORD_TEST_OUT")
            .unwrap_or_else(|_| std::env::temp_dir().join("helmp-record-test.mp4").display().to_string());
        let path = std::path::PathBuf::from(&out);
        let _ = std::fs::remove_file(&path);
        let display = objc2_core_graphics::CGMainDisplayID();
        let (tx, rx) = async_channel::unbounded();
        let audio = std::env::var("HELMP_RECORD_TEST_AUDIO").is_ok();
        let recorder = futures_lite::future::block_on(start(
            Request {
                display,
                rect: Rect::new(0.0, 0.0, 400.0, 300.0),
                scale: 2.0,
                system_audio: audio,
                microphone: false,
                path: &path,
                // 测试进程没有窗口，不在可共享的 App 列表里。
                must_exclude_self: false,
            },
            tx,
        ))
        .expect("start");
        std::thread::sleep(std::time::Duration::from_secs(3));
        let stopped = futures_lite::future::block_on(recorder.request_stop().recv()).expect("stop 回调");
        assert!(stopped.is_none(), "{stopped:?}");
        let event = futures_lite::future::block_on(async {
            futures_lite::future::or(async { rx.recv().await.ok() }, async {
                async_io_timeout().await;
                None
            })
            .await
        });
        assert_eq!(event, Some(Event::Finished));
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        assert!(len > 0, "{out} 是空的");
        println!("recorded {out} ({len} bytes)");
    }

    async fn async_io_timeout() {
        let (tx, rx) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(8));
            let _ = tx.try_send(());
        });
        let _ = rx.recv().await;
    }

    #[test]
    fn video_size_is_even_retina_pixels() {
        // H.264 只收偶数宽高：选区换成像素后取偶数，Retina 下是点数的 2 倍（录出来不糊）。
        assert_eq!(video_size(Rect::new(0.0, 0.0, 700.0, 450.0), 2.0), (1400, 900));
        assert_eq!(video_size(Rect::new(0.0, 0.0, 333.0, 201.0), 1.0), (332, 200));
        assert_eq!(video_size(Rect::new(0.0, 0.0, 100.25, 50.5), 2.0), (200, 100));
        // 极小的选区也不能是 0（编码器会直接失败）。
        assert_eq!(video_size(Rect::new(0.0, 0.0, 0.2, 0.2), 1.0), (2, 2));
    }

    #[test]
    fn bitrate_follows_pixels_so_text_stays_sharp() {
        // 用户反馈录屏糊：SCRecordingOutput 给 868×364 px 的 Retina 选区只有约 0.3 Mbps。
        // 码率要跟着像素走：Retina 上 800×500 pt（1600×1000 px）≈ 9.6 Mbps。
        assert_eq!(video_bitrate(1600, 1000, 60), 9_600_000);
        // 同一块选区，Retina（2 倍像素、4 倍像素数）的码率是普通屏的 4 倍，不能按点数算。
        let (w, h) = video_size(Rect::new(0.0, 0.0, 1200.0, 800.0), 2.0);
        assert_eq!(video_bitrate(w, h, 60), 4 * video_bitrate(1200, 800, 60));
        // 小选区也有下限（字要清楚），整块 5K 屏有上限（不写爆磁盘）。
        assert_eq!(video_bitrate(200, 100, 60), 4_000_000);
        assert_eq!(video_bitrate(5120, 2880, 60), 60_000_000);
        // 远高于原来实测的 0.3 Mbps。
        assert!(video_bitrate(868, 364, 60) > 10 * 300_000);
    }
}
