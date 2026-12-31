//! The few of FFmpeg's functions that decoding takes, found in its libraries at
//! run time. A build of FFmpeg 9 with shared libraries has them.

#[cfg(target_os = "linux")]
use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::MaybeUninit;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::slice;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Context as _;
use libloading::Library;

#[cfg(target_os = "linux")]
use crate::drm;
use crate::layout;

/// The versions of the libraries that the layouts below match.
const CODEC: u32 = 63;
const UTIL: u32 = 61;
const RESAMPLE: u32 = 7;

/// The start of an `AVFrame`, which FFmpeg makes and frees.
#[repr(C)]
struct RawFrame {
    data: [*const u8; 8],
    linesize: [c_int; 8],
    extended_data: *const *const u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
    pict_type: c_int,
    sample_aspect_ratio: [c_int; 2],
    /// The presentation time, which a packet's tag comes back as.
    pts: i64,
}

// The offsets that `layout/offsets.c` measured in FFmpeg 9.1's `AVFrame`.
const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(RawFrame, data) == 0);
    assert!(offset_of!(RawFrame, linesize) == 64);
    assert!(offset_of!(RawFrame, width) == 104);
    assert!(offset_of!(RawFrame, height) == 108);
    assert!(offset_of!(RawFrame, format) == 116);
    assert!(offset_of!(RawFrame, pts) == 136);
};

/// The start of an `AVPacket`.
#[repr(C)]
struct RawPacket {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
}

/// The start of an `AVCodecParameters`.
#[repr(C)]
struct RawParameters {
    codec_type: c_int,
    codec_id: c_int,
    codec_tag: u32,
    extradata: *mut u8,
    extradata_size: c_int,
}

/// The start of an `AVOption`: its name, its help, and where its field sits in the
/// object it belongs to.
#[repr(C)]
struct RawOption {
    name: *const c_char,
    help: *const c_char,
    offset: c_int,
}

type Context = *mut c_void;

/// `f32` samples, one plane for each channel.
const FLTP: c_int = 8;
/// The number of AAC among codecs, and of sound among media.
const AAC: c_int = 0x15002;
const AUDIO: c_int = 1;
/// What a decoder answers when it needs more data.
const AGAIN: c_int = -11;
/// FFmpeg's "no time" value, for inputs that carry no tag.
const NO_PTS: i64 = i64::MIN;
/// Zeros that a decoder may read past the end of what it is given.
const PADDING: usize = 64;
/// Only a decoder's fatal errors go to the console.
const LOG_FATAL: c_int = 8;
/// Also search a decoder's own options, which `av_opt_set` otherwise skips.
const SEARCH_CHILDREN: c_int = 1;

macro_rules! functions {
    ($codec:ident, $util:ident:
     $($(#[$when:meta])? $library:ident $name:ident($($kind:ty),*) $(-> $out:ty)?;)*) => {
        struct Functions {
            $($(#[$when])? $name: unsafe extern "C" fn($($kind),*) $(-> $out)?,)*
        }

        impl Functions {
            /// # Safety
            /// The libraries must be the versions that these are declared for.
            unsafe fn find($codec: &Library, $util: &Library) -> Result<Self, libloading::Error> {
                // SAFETY: The caller answers for it.
                unsafe {
                    Ok(Self {
                        $($(#[$when])? $name: *$library.get(stringify!($name))?,)*
                    })
                }
            }
        }
    };
}

functions! { codec, util:
    codec avcodec_find_decoder_by_name(*const c_char) -> *const c_void;
    codec avcodec_alloc_context3(*const c_void) -> Context;
    codec avcodec_free_context(*mut Context);
    codec avcodec_parameters_alloc() -> *mut RawParameters;
    codec avcodec_parameters_free(*mut *mut RawParameters);
    codec avcodec_parameters_to_context(Context, *const RawParameters) -> c_int;
    codec avcodec_open2(Context, *const c_void, *mut c_void) -> c_int;
    codec avcodec_send_packet(Context, *const RawPacket) -> c_int;
    codec avcodec_receive_frame(Context, *mut RawFrame) -> c_int;
    codec av_packet_alloc() -> *mut RawPacket;
    codec av_packet_free(*mut *mut RawPacket);
    codec av_new_packet(*mut RawPacket, c_int) -> c_int;
    codec av_packet_unref(*mut RawPacket);
    #[cfg(target_os = "linux")]
    codec avcodec_default_get_format(Context, *const c_int) -> c_int;
    util av_frame_alloc() -> *mut RawFrame;
    util av_frame_free(*mut *mut RawFrame);
    util av_opt_set(*mut c_void, *const c_char, *const c_char, c_int) -> c_int;
    util av_opt_find(*mut c_void, *const c_char, *const c_char, c_int, c_int) -> *const c_void;
    util av_mallocz(usize) -> *mut c_void;
    util av_log_set_level(c_int);
    util av_strerror(c_int, *mut c_char, usize) -> c_int;
    util av_get_pix_fmt(*const c_char) -> c_int;
    util av_buffer_ref(*const c_void) -> *mut c_void;
    util av_buffer_unref(*mut *mut c_void);
    util av_hwdevice_find_type_by_name(*const c_char) -> c_int;
    util av_hwdevice_ctx_create(*mut *mut c_void, c_int, *const c_char, *mut c_void, c_int) -> c_int;
    util av_hwframe_transfer_data(*mut RawFrame, *const RawFrame, c_int) -> c_int;
}

/// FFmpeg's libraries, which stay loaded while anything made with them lives.
#[derive(Clone)]
pub struct FFmpeg(Arc<Loaded>);

struct Loaded {
    call: Functions,
    formats: Formats,
    /// Such as "libavcodec 63.24.101, libavutil 61.19.100".
    version: String,
    /// Unloaded only once nothing can call into them.
    _libraries: [Library; 3],
}

/// The pixel formats this file reads, as this build of FFmpeg numbers them.
struct Formats {
    yuv444p: c_int,
    yuv420p: c_int,
    yuvj420p: c_int,
    nv12: c_int,
    /// Packed, four bytes a pixel: V, U, Y and then an unused byte.
    vuyx: c_int,
    /// A frame that stays on a graphics card, for D3D11VA.
    d3d11: c_int,
    /// The same for VA-API.
    #[cfg(target_os = "linux")]
    vaapi: c_int,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        log::debug!("unloading FFmpeg");
    }
}

impl FFmpeg {
    /// Load the libraries in the `ffmpeg` folder beside this program. Tests, which
    /// have no such folder, name one in `FARPANE_FFMPEG`.
    ///
    /// They stay loaded from then on. Each time they are unloaded, 18 handles of theirs
    /// are left open.
    pub fn load() -> anyhow::Result<Self> {
        static LOADED: Mutex<Option<FFmpeg>> = Mutex::new(None);
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ffmpeg) = &*loaded {
            return Ok(ffmpeg.clone());
        }
        let program = std::env::current_exe()?;
        let named = cfg!(debug_assertions).then(|| std::env::var_os("FARPANE_FFMPEG"));
        let folder: PathBuf = match named.flatten() {
            Some(folder) => folder.into(),
            None => program.with_file_name("ffmpeg"),
        };
        let ffmpeg = Self::load_from(&folder);
        // Elsewhere the folder can be in the user's home, which neither the window nor
        // the log is to name. The system's own words for what went wrong name it too.
        #[cfg(not(windows))]
        let ffmpeg = ffmpeg.map_err(|_| without_paths(&folder));
        let ffmpeg = ffmpeg.with_context(|| {
            let folder = match cfg!(windows) {
                true => folder.display().to_string(),
                false => "the ffmpeg folder".into(),
            };
            format!("loading the video decoder from {folder}. Standard works without it")
        })?;
        Ok(loaded.insert(ffmpeg).clone())
    }

    pub fn load_from(folder: &Path) -> anyhow::Result<Self> {
        log::debug!("loading FFmpeg");
        // The later ones need the earlier ones, and find them once loaded.
        let load = |name: &str, version: u32| {
            let file = if cfg!(windows) {
                format!("{name}-{version}.dll")
            } else {
                format!("lib{name}.so.{version}")
            };
            let file = folder.join(file);
            // Every function they need of the system is looked up now. A libva that
            // is too old for them then fails here, and not in the middle of a picture.
            // SAFETY: Loading these runs nothing but FFmpeg's own set-up.
            unsafe {
                #[cfg(unix)]
                {
                    use libloading::os::unix::{Library as Unix, RTLD_LOCAL, RTLD_NOW};
                    Unix::open(Some(file), RTLD_NOW | RTLD_LOCAL).map(Library::from)
                }
                #[cfg(not(unix))]
                Library::new(file)
            }
        };
        let util = load("avutil", UTIL)?;
        let resample = load("swresample", RESAMPLE)?;
        let codec = load("avcodec", CODEC)?;
        let mut versions = Vec::new();
        for (library, name, version) in [
            (&codec, "avcodec_version", CODEC),
            (&util, "avutil_version", UTIL),
        ] {
            // SAFETY: It has had this shape in every version.
            let full = unsafe { library.get::<unsafe extern "C" fn() -> u32>(name)?() };
            let found = full >> 16;
            anyhow::ensure!(found == version, "{name} is {found} instead of {version}");
            versions.push(format!("{found}.{}.{}", full >> 8 & 0xff, full & 0xff));
        }
        // SAFETY: Just checked.
        let call = unsafe { Functions::find(&codec, &util)? };
        // SAFETY: It takes any number.
        unsafe { (call.av_log_set_level)(LOG_FATAL) };
        let formats = Formats {
            yuv444p: format_number(&call, c"yuv444p")?,
            yuv420p: format_number(&call, c"yuv420p")?,
            yuvj420p: format_number(&call, c"yuvj420p")?,
            nv12: format_number(&call, c"nv12")?,
            vuyx: format_number(&call, c"vuyx")?,
            d3d11: format_number(&call, c"d3d11")?,
            #[cfg(target_os = "linux")]
            vaapi: format_number(&call, c"vaapi")?,
        };
        let version = format!("libavcodec {}, libavutil {}", versions[0], versions[1]);
        log::info!("loaded FFmpeg: {version}");
        Ok(Self(Arc::new(Loaded {
            call,
            formats,
            version,
            _libraries: [codec, resample, util],
        })))
    }

    /// The versions of its libraries, for diagnostics.
    pub fn version(&self) -> &str {
        &self.0.version
    }

    fn check(&self, code: c_int) -> anyhow::Result<()> {
        if code >= 0 {
            return Ok(());
        }
        let mut text = [0; 128];
        // SAFETY: The length is right, and one byte less leaves an end.
        unsafe { (self.0.call.av_strerror)(code, text.as_mut_ptr(), text.len() - 1) };
        let bytes = text.map(|byte| byte as u8);
        let text = CStr::from_bytes_until_nul(&bytes).expect("last byte reserved");
        anyhow::bail!("FFmpeg: {}", text.to_string_lossy())
    }
}

/// Why the libraries in `folder` did not load, without saying where that is.
#[cfg(not(windows))]
fn without_paths(folder: &Path) -> anyhow::Error {
    match folder.join(format!("libavcodec.so.{CODEC}")).exists() {
        true => anyhow::anyhow!("FFmpeg's libraries could not be loaded"),
        false => anyhow::anyhow!("FFmpeg 9 was not found"),
    }
}

/// FFmpeg's number for a pixel format, found by its name.
fn format_number(call: &Functions, name: &CStr) -> anyhow::Result<c_int> {
    // SAFETY: The name is a C string, and FFmpeg only reads it.
    let number = unsafe { (call.av_get_pix_fmt)(name.as_ptr()) };
    anyhow::ensure!(number >= 0, "FFmpeg has no pixel format {name:?}");
    Ok(number)
}

/// Where `AVCodecContext` keeps `hw_device_ctx`, for the loaded library. The option
/// table names `hwaccel_flags`, which lies just after it, so the table shows whether
/// the library has the layout that `layout.rs` has. Any mismatch refuses the route,
/// rather than writing to a guessed place.
fn device_offset(ffmpeg: &FFmpeg, context: Context) -> anyhow::Result<usize> {
    let layout = layout::context(CODEC).context("this FFmpeg's layout is not known")?;
    let call = &ffmpeg.0.call;
    let name = c"hwaccel_flags";
    // SAFETY: The context is a new AVCodecContext, whose first field is its class.
    let found = unsafe { (call.av_opt_find)(context, name.as_ptr(), ptr::null(), 0, 0) };
    anyhow::ensure!(!found.is_null(), "FFmpeg has no option {name:?}");
    // SAFETY: An option starts with the layout of `RawOption`.
    let at = unsafe { (*found.cast::<RawOption>()).offset };
    anyhow::ensure!(
        usize::try_from(at)? == layout.hwaccel_flags,
        "AVCodecContext's hardware fields are not where this FFmpeg puts them"
    );
    Ok(layout.hw_device_ctx)
}

/// VA-API's number among pixel formats, for `only_vaapi`, which is given no other
/// way to know it.
#[cfg(target_os = "linux")]
static VAAPI: AtomicI32 = AtomicI32::new(-1);

#[cfg(target_os = "linux")]
thread_local! {
    /// Set when `only_vaapi` found nothing to pick. FFmpeg can go on without a word
    /// then, taking in every picture and giving none back.
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

/// Picks VA-API from what a decoder offers, or nothing. FFmpeg's own choice would be
/// software once the card cannot take the stream. It runs on the thread that decodes,
/// as the decoder has only that one.
///
/// # Safety
/// `offered` must point to a list of pixel formats that ends with -1.
#[cfg(target_os = "linux")]
unsafe extern "C" fn only_vaapi(_: Context, mut offered: *const c_int) -> c_int {
    let wanted = VAAPI.load(Ordering::Relaxed);
    // SAFETY: The caller answers for the list, and nothing is read past its end.
    unsafe {
        while *offered != -1 {
            if *offered == wanted {
                return wanted;
            }
            offered = offered.add(1);
        }
    }
    REFUSED.set(true);
    -1
}

/// Says so in words of its own, as FFmpeg's error for it does not: "Operation not
/// permitted".
fn refused() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    anyhow::ensure!(
        !REFUSED.get(),
        "VA-API on this card does not decode this kind of video"
    );
    Ok(())
}

/// An open decoder that is given data piece by piece.
struct Decoder {
    ffmpeg: FFmpeg,
    context: Context,
    packet: *mut RawPacket,
    /// The graphics device, which this decoder owns, or null when it has none.
    device: *mut c_void,
    /// The pixel format of the pictures that stay on that device.
    surface: c_int,
}

impl Decoder {
    /// `codec` is the codec's number and what a decoder must know up front.
    /// `hardware` is a graphics device that the decoder should use, borrowed for
    /// this call, or null.
    fn open(
        ffmpeg: &FFmpeg,
        name: &CStr,
        options: &[(&CStr, &CStr)],
        codec: Option<(c_int, &[u8])>,
        hardware: *mut c_void,
    ) -> anyhow::Result<Self> {
        let call = &ffmpeg.0.call;
        let extra = codec
            .map(|(id, bytes)| -> anyhow::Result<_> {
                Ok((id, bytes, c_int::try_from(bytes.len())?))
            })
            .transpose()?;
        // SAFETY: FFmpeg makes every pointer here, and each is checked before it
        // is used. Dropping `opened` frees them if a later step fails.
        unsafe {
            let decoder = (call.avcodec_find_decoder_by_name)(name.as_ptr());
            anyhow::ensure!(!decoder.is_null(), "FFmpeg has no decoder {name:?}");
            let opened = Self {
                ffmpeg: ffmpeg.clone(),
                context: (call.avcodec_alloc_context3)(decoder),
                packet: (call.av_packet_alloc)(),
                device: ptr::null_mut(),
                surface: -1,
            };
            anyhow::ensure!(
                !opened.context.is_null() && !opened.packet.is_null(),
                "out of memory"
            );
            if let Some((id, set_up, len)) = extra {
                let mut parameters = (call.avcodec_parameters_alloc)();
                anyhow::ensure!(!parameters.is_null(), "out of memory");
                let copy = (call.av_mallocz)(set_up.len() + PADDING).cast::<u8>();
                if copy.is_null() {
                    (call.avcodec_parameters_free)(&mut parameters);
                    anyhow::bail!("out of memory");
                }
                copy.copy_from_nonoverlapping(set_up.as_ptr(), set_up.len());
                (*parameters).codec_type = AUDIO;
                (*parameters).codec_id = id;
                (*parameters).extradata = copy;
                (*parameters).extradata_size = len;
                let copied = (call.avcodec_parameters_to_context)(opened.context, parameters);
                (call.avcodec_parameters_free)(&mut parameters);
                ffmpeg.check(copied)?;
            }
            for (option, value) in options {
                let (option, value) = (option.as_ptr(), value.as_ptr());
                ffmpeg.check((call.av_opt_set)(
                    opened.context,
                    option,
                    value,
                    SEARCH_CHILDREN,
                ))?;
            }
            if !hardware.is_null() {
                let device_at = device_offset(ffmpeg, opened.context)?;
                // A new context holds no device, so the slot must be empty.
                let slot = opened.context.cast::<u8>().add(device_at);
                anyhow::ensure!(
                    slot.cast::<usize>().read_unaligned() == 0,
                    "AVCodecContext has a device before it is set"
                );
                let reference = (call.av_buffer_ref)(hardware);
                anyhow::ensure!(!reference.is_null(), "out of memory");
                slot.cast::<*mut c_void>().write_unaligned(reference);
            }
            ffmpeg.check((call.avcodec_open2)(
                opened.context,
                decoder,
                ptr::null_mut(),
            ))?;
            Ok(opened)
        }
    }

    /// Has it take VA-API or nothing. Call before the first picture goes in.
    #[cfg(target_os = "linux")]
    fn refuse_software(&mut self) -> anyhow::Result<()> {
        let layout = layout::context(CODEC).context("this FFmpeg's layout is not known")?;
        // This also checks that the rest of the layout is the library's.
        device_offset(&self.ffmpeg, self.context)?;
        VAAPI.store(self.ffmpeg.0.formats.vaapi, Ordering::Relaxed);
        let usual = self.ffmpeg.0.call.avcodec_default_get_format as usize;
        type Pick = unsafe extern "C" fn(Context, *const c_int) -> c_int;
        // SAFETY: The offset lies within an AVCodecContext of this version. It is
        // written only if it holds what a new context has there, FFmpeg's own
        // callback, so it is that field, and the new one has its shape.
        unsafe {
            let slot = self.context.cast::<u8>().add(layout.get_format);
            anyhow::ensure!(
                slot.cast::<usize>().read_unaligned() == usual,
                "AVCodecContext's get_format is not where this FFmpeg puts it"
            );
            slot.cast::<Pick>().write_unaligned(only_vaapi);
        }
        Ok(())
    }

    /// Decode what these parts hold together, with `pts` on the packet, which
    /// FFmpeg gives back on the pictures made from it. Returns every picture that
    /// came out, oldest first. Those on a graphics device stay there until
    /// [`Self::in_memory`] gets them, as that can take longer than decoding.
    fn decode(&mut self, parts: &[&[u8]], pts: i64) -> anyhow::Result<Vec<Frame>> {
        let call = &self.ffmpeg.0.call;
        let len = parts
            .iter()
            .try_fold(0usize, |n, part| n.checked_add(part.len()))
            .context("packet too large")?;
        // SAFETY: The packet has room for all parts, and FFmpeg keeps its own
        // reference to that room after the packet lets go of it.
        unsafe {
            self.ffmpeg
                .check((call.av_new_packet)(self.packet, len.try_into()?))?;
            (*self.packet).pts = pts;
            #[cfg(target_os = "linux")]
            REFUSED.set(false);
            let mut to = (*self.packet).data;
            for part in parts {
                to.copy_from_nonoverlapping(part.as_ptr(), part.len());
                to = to.add(part.len());
            }
            let sent = (call.avcodec_send_packet)(self.context, self.packet);
            (call.av_packet_unref)(self.packet);
            refused()?;
            self.ffmpeg.check(sent)?;
        }
        let mut frames = Vec::new();
        loop {
            let frame = Frame::empty(&self.ffmpeg)?;
            // SAFETY: Both are open.
            let received =
                unsafe { (call.avcodec_receive_frame)(self.context, frame.raw.as_ptr()) };
            refused()?;
            match received {
                AGAIN => return Ok(frames),
                received => self.ffmpeg.check(received)?,
            }
            // FFmpeg falls back to a picture in memory when the card cannot take the
            // stream, as for 4:4:4. That is an error here, so the route falls back.
            anyhow::ensure!(
                self.device.is_null() || frame.get().format == self.surface,
                "the decoder did not keep the picture on the graphics card"
            );
            frames.push(frame);
        }
    }

    /// This picture, copied to memory if it is on the graphics device. The device has
    /// room for few pictures, so only one may wait for this while others are decoded.
    fn in_memory(&self, frame: Frame) -> anyhow::Result<Frame> {
        match self.device.is_null() {
            true => Ok(frame),
            false => self.download(&frame),
        }
    }

    /// Copies a picture from the graphics device to memory: from Direct3D 11 as NV12,
    /// and from VA-API as the driver keeps it, NV12 or VUYX for 4:4:4.
    fn download(&self, source: &Frame) -> anyhow::Result<Frame> {
        let call = &self.ffmpeg.0.call;
        let target = Frame::empty(&self.ffmpeg)?;
        let (width, height, pts) = {
            let raw = source.get();
            (raw.width, raw.height, raw.pts)
        };
        // With none of these set, FFmpeg picks them by what is on the device.
        if self.surface == self.ffmpeg.0.formats.d3d11 {
            // SAFETY: The target is ours and was just made, so its fields may be set
            // before FFmpeg fills its buffers.
            unsafe {
                let raw = target.raw.as_ptr();
                (*raw).format = self.ffmpeg.0.formats.nv12;
                (*raw).width = width;
                (*raw).height = height;
            }
        }
        // SAFETY: Both frames are ours and live across the call.
        let copied =
            unsafe { (call.av_hwframe_transfer_data)(target.raw.as_ptr(), source.raw.as_ptr(), 0) };
        self.ffmpeg.check(copied)?;
        // SAFETY: As above.
        unsafe { (*target.raw.as_ptr()).pts = pts };
        Ok(target)
    }
}

/// Keeps the Intel driver's control library loaded until the process ends, once a
/// decoder has brought it in. The driver unloads it with its last device, but can
/// still have a thread that lists the graphics cards in there. That thread then
/// returned to code that was gone, and Farpane crashed.
#[cfg(windows)]
fn keep_driver() {
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
    };
    use windows::core::w;

    static KEPT: AtomicBool = AtomicBool::new(false);
    if KEPT.load(Ordering::Relaxed) {
        return;
    }
    let mut library = HMODULE::default();
    // SAFETY: The name is a constant string, and the handle is alive for the call.
    let kept = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN,
            w!("IntelControlLib.dll"),
            &mut library,
        )
    };
    // It is not loaded without an Intel adapter, or before one was used.
    KEPT.store(kept.is_ok(), Ordering::Relaxed);
}

#[cfg(not(windows))]
fn keep_driver() {}

impl Drop for Decoder {
    fn drop(&mut self) {
        keep_driver();
        let call = &self.ffmpeg.0.call;
        // SAFETY: Both are ours, and freeing nothing is allowed. The context
        // releases its own reference to the device first.
        unsafe {
            (call.av_packet_free)(&mut self.packet);
            (call.avcodec_free_context)(&mut self.context);
            (call.av_buffer_unref)(&mut self.device);
        }
    }
}

/// Rows of bytes, with what may be unwritten memory between them.
struct Plane<'a> {
    bytes: &'a [MaybeUninit<u8>],
    pitch: usize,
    /// The bytes in a row, and the rows.
    size: (usize, usize),
}

impl<'a> Plane<'a> {
    fn rows(&self) -> impl Iterator<Item = &'a [u8]> + use<'a> {
        let (width, height) = self.size;
        let rows = self.bytes.chunks(self.pitch).take(height);
        // SAFETY: A decoder writes all the pixels of a picture that it hands over, and
        // these are only its pixels.
        rows.map(move |row| unsafe { row[..width].assume_init_ref() })
    }
}

struct Frame {
    raw: NonNull<RawFrame>,
    ffmpeg: FFmpeg,
}

// SAFETY: Only its owner reaches the `AVFrame`, which no thread is tied to. Its
// pixels are in memory that FFmpeg counts references to with atomics, and that any
// thread may give back. A decoder can go on reading them for the next pictures, but
// never writes to a picture that it has handed over, and nothing here does either.
// It is not `Sync`, as nothing needs that.
unsafe impl Send for Frame {}

impl Frame {
    /// A new one, for FFmpeg to fill.
    fn empty(ffmpeg: &FFmpeg) -> anyhow::Result<Self> {
        // SAFETY: The loaded allocator takes no arguments. The frame owns its non-null
        // result, and keeps the library loaded until that is freed.
        let raw = unsafe { (ffmpeg.0.call.av_frame_alloc)() };
        Ok(Self {
            raw: NonNull::new(raw).context("out of memory")?,
            ffmpeg: ffmpeg.clone(),
        })
    }

    fn get(&self) -> &RawFrame {
        // SAFETY: It lives until `self` is dropped.
        unsafe { self.raw.as_ref() }
    }

    /// One of its planes, whose rows are `width` bytes long. That and `height` are
    /// what the format makes of the size that the frame says it has.
    fn plane(&self, plane: usize, (width, height): (usize, usize)) -> anyhow::Result<Plane<'_>> {
        const MISSING: &str = "the Mac sent video with missing pixels";
        let raw = self.get();
        // Below zero, the rows would go from the bottom.
        let pitch = usize::try_from(raw.linesize[plane]).context(MISSING)?;
        let start = raw.data[plane].cast::<MaybeUninit<u8>>();
        let last = height.checked_sub(1).context(MISSING)?;
        anyhow::ensure!(!start.is_null() && (1..=pitch).contains(&width), MISSING);
        let len = pitch
            .checked_mul(last)
            .and_then(|len| len.checked_add(width));
        let len = len.context(MISSING)?;
        Ok(Plane {
            // SAFETY: FFmpeg makes room for `height` rows that start `pitch` apart,
            // and it lives as long as the frame. The bytes between two rows may
            // never have been written, which this type allows.
            bytes: unsafe { slice::from_raw_parts(start, len) },
            pitch,
            size: (width, height),
        })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: It is ours.
        unsafe { (self.ffmpeg.0.call.av_frame_free)(&mut self.raw.as_ptr()) };
    }
}

/// How much colour a picture has: for every pixel, or for each 2 × 2 block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chroma {
    /// 4:4:4, the Mac's default.
    Full,
    /// 4:2:0, which every PC with a decoder can take.
    Half,
}

/// The pixels of one picture: FFmpeg's own planes, or planes made here.
enum Pixels {
    Ffmpeg(Frame),
    /// They go back there once the picture is dropped.
    Made([Vec<u8>; 3], Arc<Spares>),
}

/// One picture of the Mac's screen, in 8-bit Y, Cb and Cr.
pub struct VideoFrame {
    pixels: Pixels,
    size: (u16, u16),
    chroma: Chroma,
}

/// How many old pictures' planes are kept for reuse.
const SPARES: usize = 4;

/// Planes from dropped pictures. Filling memory that has never been used costs
/// about as much time as the copy itself, so new pictures reuse these.
#[derive(Default)]
struct Spares(Mutex<Vec<[Vec<u8>; 3]>>);

impl Spares {
    /// Planes to fill, from an old picture when there is one.
    fn take(&self) -> [Vec<u8>; 3] {
        let Ok(mut spares) = self.0.lock() else {
            return Default::default();
        };
        spares.pop().unwrap_or_default()
    }

    fn give(&self, planes: [Vec<u8>; 3]) {
        let Ok(mut spares) = self.0.lock() else {
            return;
        };
        if spares.len() < SPARES {
            spares.push(planes);
        }
    }
}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        if let Pixels::Made(planes, spares) = &mut self.pixels {
            spares.give(std::mem::take(planes));
        }
    }
}

/// The width and height of each plane, Y first, for a picture and its chroma.
fn plane_dims(size: (u16, u16), chroma: Chroma) -> [(usize, usize); 3] {
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    match chroma {
        Chroma::Full => [(width, height); 3],
        Chroma::Half => {
            let half = (width.div_ceil(2), height.div_ceil(2));
            [(width, height), half, half]
        }
    }
}

/// How FFmpeg laid out the pixels of a frame.
enum Layout {
    /// Three planes, with the chroma at this size.
    Planar(Chroma),
    /// Packed V, U, Y and an unused byte for each pixel.
    Packed,
    /// Y, then U and V interleaved.
    Interleaved,
}

impl VideoFrame {
    fn new(frame: Frame, spares: &Arc<Spares>) -> anyhow::Result<Self> {
        let raw = frame.get();
        let size = (u16::try_from(raw.width)?, u16::try_from(raw.height)?);
        anyhow::ensure!(size.0 > 0 && size.1 > 0, "the Mac sent an empty picture");
        let formats = &frame.ffmpeg.0.formats;
        let layout = match raw.format {
            format if format == formats.yuv444p => Layout::Planar(Chroma::Full),
            format if format == formats.yuv420p || format == formats.yuvj420p => {
                Layout::Planar(Chroma::Half)
            }
            format if format == formats.vuyx => Layout::Packed,
            format if format == formats.nv12 => Layout::Interleaved,
            format => anyhow::bail!("the Mac sent video of another kind (format {format})"),
        };
        let made = |planes| Pixels::Made(planes, Arc::clone(spares));
        let (pixels, chroma) = match layout {
            Layout::Planar(chroma) => {
                let dims = plane_dims(size, chroma);
                for (plane, dims) in dims.into_iter().enumerate() {
                    frame.plane(plane, dims)?;
                }
                (Pixels::Ffmpeg(frame), chroma)
            }
            Layout::Packed => (made(unpack(&frame, size, spares.take())?), Chroma::Full),
            Layout::Interleaved => (made(split(&frame, size, spares.take())?), Chroma::Half),
        };
        Ok(Self {
            pixels,
            size,
            chroma,
        })
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn chroma(&self) -> Chroma {
        self.chroma
    }

    /// Y, Cb and Cr, one byte for each sample, and how far apart rows start. What is
    /// between the rows may never have been written, so [`Self::rows`] is there to
    /// read them.
    pub fn planes(&self) -> [(&[MaybeUninit<u8>], usize); 3] {
        self.whole().map(|plane| (plane.bytes, plane.pitch))
    }

    /// The rows of Y, Cb or Cr, each with one byte for each sample.
    pub fn rows(&self, plane: usize) -> impl Iterator<Item = &[u8]> {
        self.whole()[plane].rows()
    }

    fn whole(&self) -> [Plane<'_>; 3] {
        let dims = plane_dims(self.size, self.chroma);
        std::array::from_fn(|plane| match &self.pixels {
            Pixels::Ffmpeg(frame) => frame
                .plane(plane, dims[plane])
                .expect("`new` found all of them"),
            Pixels::Made(planes, _) => Plane {
                // SAFETY: Bytes that have a value may be seen as some that may not.
                bytes: unsafe {
                    slice::from_raw_parts(planes[plane].as_ptr().cast(), planes[plane].len())
                },
                pitch: dims[plane].0,
                size: dims[plane],
            },
        })
    }
}

/// Splits packed pixels, of V, U, Y and an unused byte each, into three planes.
fn unpack(
    frame: &Frame,
    size: (u16, u16),
    mut planes: [Vec<u8>; 3],
) -> anyhow::Result<[Vec<u8>; 3]> {
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    let packed = frame.plane(0, (4 * width, height))?;
    for plane in &mut planes {
        plane.resize(width * height, 0);
    }
    let [luma, cb, cr] = &mut planes;
    for (row, line) in packed.rows().enumerate() {
        let span = row * width..(row + 1) * width;
        let pixels = line.as_chunks::<4>().0.iter().zip(
            luma[span.clone()]
                .iter_mut()
                .zip(cb[span.clone()].iter_mut())
                .zip(cr[span].iter_mut()),
        );
        for (pixel, ((y, u), v)) in pixels {
            *y = pixel[2];
            *u = pixel[1];
            *v = pixel[0];
        }
    }
    Ok(planes)
}

/// Copies a Y plane, and splits interleaved U and V into planes of their own.
fn split(
    frame: &Frame,
    size: (u16, u16),
    mut planes: [Vec<u8>; 3],
) -> anyhow::Result<[Vec<u8>; 3]> {
    let (width, height) = (usize::from(size.0), usize::from(size.1));
    let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
    let luma = frame.plane(0, (width, height))?;
    let chroma = frame.plane(1, (2 * half_width, half_height))?;
    planes[0].resize(width * height, 0);
    planes[1].resize(half_width * half_height, 0);
    planes[2].resize(half_width * half_height, 0);
    for (row, line) in luma.rows().enumerate() {
        planes[0][row * width..(row + 1) * width].copy_from_slice(line);
    }
    for (row, line) in chroma.rows().enumerate() {
        for (column, pair) in line.as_chunks::<2>().0.iter().enumerate() {
            let at = row * half_width + column;
            planes[1][at] = pair[0];
            planes[2][at] = pair[1];
        }
    }
    Ok(planes)
}

/// Where a `Video` decodes, from the best route to the last resort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// NVIDIA's decoder, on the card.
    Nvidia,
    /// Intel's Quick Sync, on the integrated graphics.
    Intel,
    /// Windows' own D3D11VA, on an AMD card if there is one, and otherwise on the
    /// default adapter.
    D3D11,
    /// VA-API, on Linux, for Intel's and AMD's graphics.
    Vaapi,
    /// FFmpeg's own decoder, on the processor.
    Software,
}

impl Route {
    fn decoder(self) -> &'static CStr {
        match self {
            Route::Nvidia => c"hevc_cuvid",
            Route::Intel => c"hevc_qsv",
            Route::D3D11 | Route::Vaapi | Route::Software => c"hevc",
        }
    }

    fn options(self) -> &'static [(&'static CStr, &'static CStr)] {
        match self {
            // Without this, the decoder holds every picture back until the next.
            Route::Nvidia => &[(c"flags", c"low_delay")],
            // One picture in flight, so none waits for the next.
            Route::Intel => &[(c"async_depth", c"1")],
            // D3D11VA is used with one thread, as FFmpeg documents for it. VA-API too,
            // which also keeps `only_vaapi` on the thread that decodes.
            Route::D3D11 | Route::Vaapi => &[(c"threads", c"1")],
            // Each thread works on a picture of its own. Several on one picture gain
            // nothing, as the Mac's video is not made for that.
            Route::Software => &[(c"threads", c"4"), (c"thread_type", c"frame")],
        }
    }

    /// Those on graphics cards, the fastest first.
    #[cfg(not(target_os = "linux"))]
    pub const CARDS: [Route; 3] = [Route::Nvidia, Route::Intel, Route::D3D11];
    /// Those on graphics cards, the fastest first.
    #[cfg(target_os = "linux")]
    pub const CARDS: [Route; 2] = [Route::Nvidia, Route::Vaapi];

    pub fn is_card(self) -> bool {
        self != Route::Software
    }

    /// The name of the graphics card that it uses, if that is known.
    pub fn card(self) -> Option<String> {
        let vendor = match self {
            Route::Nvidia => NVIDIA,
            Route::Intel => INTEL,
            Route::D3D11 => AMD,
            #[cfg(target_os = "linux")]
            Route::Vaapi => {
                let node = drm::for_vaapi(drm::nodes()).into_iter().next()?;
                return Some(node.adapter().name);
            }
            #[cfg(not(target_os = "linux"))]
            Route::Vaapi => return None,
            Route::Software => return None,
        };
        let card = adapters().into_iter().find(|card| card.vendor == vendor)?;
        Some(card.name)
    }
}

/// The makers of graphics cards, as PCI numbers them.
pub(crate) const INTEL: u32 = 0x8086;
pub(crate) const AMD: u32 = 0x1002;
pub(crate) const NVIDIA: u32 = 0x10de;

/// Decodes the Mac's HEVC, 4:4:4 or 4:2:0, on the best route that works here.
pub struct Video {
    decoder: Decoder,
    route: Route,
    spares: Arc<Spares>,
    /// Pictures that went in and have not come out.
    held: usize,
    /// The routes that failed, and this one.
    tried: Vec<Route>,
    /// Nothing has been decoded yet, so it has neither settings nor pictures.
    fresh: bool,
}

/// Pictures that software holds back, one less than it has threads.
const HELD_BACK: usize = 3;

/// A part that can only come before a new picture. Without one the decoders on
/// graphics cards hold every picture back until the next has begun. It is there
/// twice, because a part ends only where the next one begins.
const NEXT_PICTURE: [u8; 14] = [0, 0, 0, 1, 0x46, 0x01, 0x50, 0, 0, 0, 1, 0x46, 0x01, 0x50];

/// Two pictures of 4:4:4 HEVC, made from a synthetic test pattern.
const SAMPLE_444: &[u8] = include_bytes!("sample_444.hevc");
/// Two pictures of 4:2:0 HEVC, made from a synthetic test pattern.
const SAMPLE_420: &[u8] = include_bytes!("sample_420.hevc");

impl Video {
    /// Opens `first`, or otherwise the fastest route that opens. Software is the
    /// last.
    pub fn new(ffmpeg: &FFmpeg, first: Route) -> anyhow::Result<Self> {
        Self::open(ffmpeg, first, Vec::new())
    }

    pub fn in_software(ffmpeg: &FFmpeg) -> anyhow::Result<Self> {
        Self::on_route(ffmpeg, Route::Software)
    }

    /// Whether software decodes both built-in samples, in 4:4:4 and in 4:2:0.
    pub fn software_decodes(ffmpeg: &FFmpeg) -> bool {
        let samples = [(SAMPLE_444, Chroma::Full), (SAMPLE_420, Chroma::Half)];
        samples.into_iter().all(|(sample, chroma)| {
            let Ok(mut video) = Self::in_software(ffmpeg) else {
                return false;
            };
            // Its threads hold pictures back until more come.
            (0..2 * HELD_BACK).any(
                |_| matches!(video.decode(sample), Ok(Some(frame)) if frame.chroma() == chroma),
            )
        })
    }

    /// Opens exactly this route. Fails if this PC cannot use it, with no fallback.
    pub fn on_route(ffmpeg: &FFmpeg, route: Route) -> anyhow::Result<Self> {
        anyhow::ensure!(
            route != Route::Intel || intel_present(),
            "this PC has no Intel graphics adapter"
        );
        if route == Route::D3D11 {
            return Self::open_d3d11(ffmpeg, adapter_index(AMD));
        }
        #[cfg(target_os = "linux")]
        if route == Route::Vaapi {
            return Self::open_vaapi(ffmpeg);
        }
        #[cfg(not(target_os = "linux"))]
        anyhow::ensure!(route != Route::Vaapi, "VA-API is only used on Linux");
        let (name, options) = (route.decoder(), route.options());
        let decoder = Decoder::open(ffmpeg, name, options, None, ptr::null_mut())?;
        Ok(Self::opened(decoder, route))
    }

    fn opened(decoder: Decoder, route: Route) -> Self {
        Self {
            decoder,
            route,
            spares: Arc::default(),
            held: 0,
            tried: vec![route],
            fresh: true,
        }
    }

    /// Opens D3D11VA on the adapter with this index in DXGI's list, as
    /// `adapter_index` finds it.
    pub fn on_d3d11_adapter(ffmpeg: &FFmpeg, adapter: u32) -> anyhow::Result<Self> {
        Self::open_d3d11(ffmpeg, Some(adapter))
    }

    fn open_d3d11(ffmpeg: &FFmpeg, adapter: Option<u32>) -> anyhow::Result<Self> {
        let adapter = adapter
            .map(|index| CString::new(index.to_string()))
            .transpose()?;
        let surface = ffmpeg.0.formats.d3d11;
        Self::open_on_device(
            ffmpeg,
            Route::D3D11,
            c"d3d11va",
            adapter.as_deref(),
            surface,
        )
    }

    /// Opens a route that decodes on a graphics device of FFmpeg's type `kind`, the
    /// one named `device_name` if given, into pictures of the format `surface`.
    fn open_on_device(
        ffmpeg: &FFmpeg,
        route: Route,
        kind: &CStr,
        device_name: Option<&CStr>,
        surface: c_int,
    ) -> anyhow::Result<Self> {
        let call = &ffmpeg.0.call;
        // SAFETY: The name is a C string that FFmpeg only reads.
        let found = unsafe { (call.av_hwdevice_find_type_by_name)(kind.as_ptr()) };
        let called = match route {
            Route::D3D11 => "D3D11VA",
            _ => "VA-API",
        };
        anyhow::ensure!(found >= 0, "FFmpeg has no {called}");
        let name = device_name.map_or(ptr::null(), CStr::as_ptr);
        let mut device = ptr::null_mut();
        // SAFETY: The device pointer and the name are alive for the call, and the
        // option dictionary is none.
        let created =
            unsafe { (call.av_hwdevice_ctx_create)(&mut device, found, name, ptr::null_mut(), 0) };
        // Also for a decoder that does not open, which gives the device up again.
        keep_driver();
        ffmpeg.check(created)?;
        match Decoder::open(ffmpeg, route.decoder(), route.options(), None, device) {
            Ok(mut decoder) => {
                decoder.device = device;
                decoder.surface = surface;
                Ok(Self::opened(decoder, route))
            }
            Err(error) => {
                // SAFETY: The device is ours and nothing else refers to it.
                unsafe { (call.av_buffer_unref)(&mut device) };
                Err(error)
            }
        }
    }

    /// Opens VA-API on the first Intel or AMD render node that has a driver for it.
    #[cfg(target_os = "linux")]
    fn open_vaapi(ffmpeg: &FFmpeg) -> anyhow::Result<Self> {
        let mut failed = None;
        for node in drm::for_vaapi(drm::nodes()) {
            match Self::open_vaapi_on(ffmpeg, &node.path) {
                Ok(video) => return Ok(video),
                Err(error) => {
                    let error = error.context(format!("VA-API on {}", node.path.display()));
                    log::debug!("{error:#}");
                    failed = Some(error);
                }
            }
        }
        Err(failed.unwrap_or_else(|| anyhow::anyhow!("this PC has no Intel or AMD graphics")))
    }

    /// The node is named, as this FFmpeg, without libdrm, cannot choose one by what
    /// drives it.
    #[cfg(target_os = "linux")]
    fn open_vaapi_on(ffmpeg: &FFmpeg, node: &Path) -> anyhow::Result<Self> {
        let node = CString::new(node.as_os_str().as_bytes())?;
        let surface = ffmpeg.0.formats.vaapi;
        let mut video = Self::open_on_device(ffmpeg, Route::Vaapi, c"vaapi", Some(&node), surface)?;
        video.decoder.refuse_software()?;
        Ok(video)
    }

    /// Opens this route, or the next one that was not `tried` and opens.
    fn open(ffmpeg: &FFmpeg, mut route: Route, mut tried: Vec<Route>) -> anyhow::Result<Self> {
        loop {
            tried.push(route);
            match Self::on_route(ffmpeg, route) {
                Ok(video) => return Ok(Self { tried, ..video }),
                Err(error) => route = next(route, &tried).ok_or(error)?,
            }
        }
    }

    pub fn route(&self) -> Route {
        self.route
    }

    /// Decode one whole picture, each part behind a start code. Several
    /// pictures can go in before the first comes out. After an error the next
    /// picture has to be a keyframe. An error moves on to the next route.
    pub fn decode(&mut self, annex_b: &[u8]) -> anyhow::Result<Option<VideoFrame>> {
        Ok(self
            .decode_tagged(annex_b, NO_PTS)?
            .pop()
            .map(|(_, frame)| frame))
    }

    /// Like `decode`, but each input carries a tag, given as its presentation time.
    /// Every picture that comes out comes back with the tag of the input it was made
    /// from, oldest first. If a route loses tags, the tags will not match.
    pub fn decode_tagged(
        &mut self,
        annex_b: &[u8],
        tag: i64,
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        self.decode_waiting(&[(annex_b, tag)])
    }

    /// Like [`Self::decode_tagged`], for several pictures that are waiting. A new
    /// decoder begins with the last keyframe among them that brings its settings,
    /// also if it takes over from a route that failed. Without one that is an error,
    /// as it could show nothing or wrong pictures without a word.
    pub fn decode_waiting(
        &mut self,
        pictures: &[(&[u8], i64)],
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        self.decode_batch(pictures, false)
    }

    /// Catch up on complete pictures already waiting. Every reference picture still
    /// goes through the codec, but only the latest output needs its pixels copied from
    /// the graphics card and unpacked.
    /// Never use this for strips, where each output covers a different area.
    pub fn decode_latest(
        &mut self,
        pictures: &[(&[u8], i64)],
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        self.decode_batch(pictures, true)
    }

    fn decode_batch(
        &mut self,
        mut pictures: &[(&[u8], i64)],
        latest: bool,
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        let mut failure: Option<anyhow::Error> = None;
        loop {
            if self.fresh {
                let start = pictures.iter().rposition(|(bytes, _)| is_start(bytes));
                let Some(start) = start else {
                    const WAITS: &str = "a new decoder waits for a keyframe with its settings";
                    // No other route could do more with these.
                    return Err(match failure {
                        Some(error) => error.context(WAITS),
                        None => anyhow::anyhow!(WAITS),
                    });
                };
                pictures = &pictures[start..];
            }
            let decoded = if self.route == Route::Nvidia && pictures.len() > 1 {
                self.feed_together(pictures, latest)
            } else {
                self.feed_each(pictures, latest)
            };
            let error = match decoded {
                Ok(frames) => {
                    self.fresh = false;
                    return Ok(frames);
                }
                Err(error) => error,
            };
            let Some(other) = next(self.route, &self.tried) else {
                return Err(error);
            };
            log::warn!("{:?} failed, so {other:?} decodes: {error:#}", self.route);
            let ffmpeg = self.decoder.ffmpeg.clone();
            *self = Self::open(&ffmpeg, other, self.tried.clone())?;
            failure = Some(error);
        }
    }

    /// NVIDIA's decoder works on several pictures at the same time, which took a
    /// third less time. They share a packet, and with it a tag, so they go by their
    /// order.
    fn feed_together(
        &mut self,
        pictures: &[(&[u8], i64)],
        latest: bool,
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        let bytes = pictures.iter().map(|&(bytes, _)| bytes);
        let parts: Vec<_> = bytes.chain([&NEXT_PICTURE[..]]).collect();
        let frames = self.decoder.decode(&parts, NO_PTS)?;
        let mut frames = in_order(pictures.iter().map(|&(_, tag)| tag).collect(), frames)?;
        if latest {
            frames.drain(..frames.len().saturating_sub(1));
        }
        let unpacked = |(tag, frame)| Ok((tag, VideoFrame::new(frame, &self.spares)?));
        frames.into_iter().map(unpacked).collect()
    }

    fn feed_each(
        &mut self,
        pictures: &[(&[u8], i64)],
        latest: bool,
    ) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        let mut frames = Vec::new();
        let mut last = None;
        for &(bytes, tag) in pictures {
            let decoded = self.decoder.decode(&[bytes, &NEXT_PICTURE], tag)?;
            self.held = (self.held + 1).saturating_sub(decoded.len());
            for frame in decoded {
                if latest {
                    last = Some(frame);
                } else {
                    frames.push(self.picture(frame)?);
                }
            }
        }
        if let Some(frame) = last {
            frames.push(self.picture(frame)?);
        }
        Ok(frames)
    }

    fn picture(&self, frame: Frame) -> anyhow::Result<(i64, VideoFrame)> {
        let pts = frame.get().pts;
        let frame = self.decoder.in_memory(frame)?;
        VideoFrame::new(frame, &self.spares).map(|video| (pts, video))
    }

    /// Whether pictures that went in come out only once more follow. A screen that
    /// stands still sends no more, so [`Self::push_out`] gets them then.
    pub fn holds_back(&self) -> bool {
        self.route == Route::Software && self.held > 0
    }

    /// Get the pictures that are held back, oldest first. Decoding goes on as
    /// before afterwards.
    pub fn push_out(&mut self) -> anyhow::Result<Vec<(i64, VideoFrame)>> {
        self.held = 0;
        let mut frames = Vec::new();
        for _ in 0..HELD_BACK {
            // No picture is in it, but it takes a thread's turn like one.
            for frame in self.decoder.decode(&[&NEXT_PICTURE], NO_PTS)? {
                frames.push(self.picture(frame)?);
            }
        }
        Ok(frames)
    }
}

/// Gives each frame the tag in its place. With one too few or too many, nothing says
/// which belong together.
fn in_order<T>(tags: Vec<i64>, frames: Vec<T>) -> anyhow::Result<Vec<(i64, T)>> {
    let (went_in, came_out) = (tags.len(), frames.len());
    anyhow::ensure!(
        went_in == came_out,
        "{came_out} pictures came out of {went_in}"
    );
    Ok(tags.into_iter().zip(frames).collect())
}

/// Whether a decoder can begin with this picture: a keyframe that comes with all the
/// settings (VPS, SPS and PPS).
fn is_start(annex_b: &[u8]) -> bool {
    let parts = annex_b.windows(4).filter(|part| part[..3] == [0, 0, 1]);
    let mut settings = [false; 3];
    for kind in parts.map(|part| part[3] >> 1 & 0x3f) {
        match kind {
            32..=34 => settings[usize::from(kind) - 32] = true,
            // The settings come before the first slice.
            0..32 => return (16..=23).contains(&kind) && settings == [true; 3],
            _ => {}
        }
    }
    false
}

/// The route to try when this one fails. Nothing takes the place of software.
fn next(route: Route, tried: &[Route]) -> Option<Route> {
    let mut others = Route::CARDS.into_iter().chain([Route::Software]);
    others.find(|other| route != Route::Software && !tried.contains(other))
}

/// Where to decode, and the kind of color to ask the Mac for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub route: Route,
    pub chroma: Chroma,
}

impl Plan {
    /// The first of [`Route::CARDS`] that decodes 4:4:4. Otherwise the first for 4:2:0.
    /// If no card decodes either, software does it, and 4:4:4 keeps the color.
    /// `wanted` comes before them if it works here at all.
    ///
    /// Direct3D 11 can only be wanted for an AMD card. The others do better on their
    /// own route, and one of an unknown maker gets it anyway.
    pub fn new(ffmpeg: &FFmpeg, wanted: Option<Route>) -> Self {
        let software = Self {
            route: Route::Software,
            chroma: Chroma::Full,
        };
        if wanted == Some(Route::Software) {
            return software;
        }
        let wanted = wanted.filter(|&route| route != Route::D3D11 || route.card().is_some());
        let on = |routes: &[Route]| {
            let plans = [Chroma::Full, Chroma::Half].into_iter().flat_map(|chroma| {
                let plan = move |&route| Self { route, chroma };
                routes.iter().map(plan)
            });
            let mut plans = plans.collect::<Vec<_>>().into_iter();
            plans.find(|plan| plan.works(ffmpeg))
        };
        wanted
            .and_then(|route| on(&[route]))
            .or_else(|| on(&Route::CARDS))
            .unwrap_or(software)
    }

    /// Whether the route decodes a sample of this kind, without falling back.
    fn works(self, ffmpeg: &FFmpeg) -> bool {
        let Ok(mut video) = Video::on_route(ffmpeg, self.route) else {
            return false;
        };
        let sample = match self.chroma {
            Chroma::Full => SAMPLE_444,
            Chroma::Half => SAMPLE_420,
        };
        // No other route takes its place, which would say nothing about this one.
        video.tried = [Route::CARDS.as_slice(), &[Route::Software]].concat();
        // The second feed releases the picture the first one holds back.
        (0..2)
            .map(|_| video.decode(sample))
            .map_while(Result::ok)
            .any(|picture| picture.is_some_and(|frame| frame.chroma() == self.chroma))
    }
}

/// A graphics card, or graphics in the processor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub vendor: u32,
    /// Such as "Intel(R) UHD Graphics 770".
    pub name: String,
}

/// This PC's graphics adapters, in DXGI's order.
#[cfg(windows)]
pub fn adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: The factory is only asked for adapters, and it is dropped on return.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    // It fails for the index after the last one, and for every later one.
    (0..)
        // SAFETY: Any index may be asked for.
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
        .map(|adapter| {
            // SAFETY: The adapter is valid until it is dropped.
            let known = unsafe { adapter.GetDesc1() }.unwrap_or_default();
            let name = known.Description.split(|&unit| unit == 0).next();
            Adapter {
                vendor: known.VendorId,
                name: String::from_utf16_lossy(name.unwrap_or_default()),
            }
        })
        .collect()
}

/// This PC's graphics adapters, in the order of their render nodes.
#[cfg(target_os = "linux")]
pub fn adapters() -> Vec<Adapter> {
    drm::nodes().iter().map(drm::Node::adapter).collect()
}

/// The index in [`adapters`] of the first adapter from this vendor. On Windows that
/// is DXGI's list, whose index D3D11VA takes as its device name.
pub fn adapter_index(vendor: u32) -> Option<u32> {
    let index = adapters().iter().position(|one| one.vendor == vendor)?;
    index.try_into().ok()
}

/// Whether this PC has an Intel graphics adapter, which Quick Sync needs. This
/// keeps another maker's card from being taken for one.
fn intel_present() -> bool {
    adapter_index(INTEL).is_some()
}

/// Decodes the Mac's sound.
pub struct Sound(Decoder);

impl Sound {
    /// For 48,000 samples a second in stereo. `set_up` is what the Mac leaves
    /// unsaid about its AAC.
    pub fn new(ffmpeg: &FFmpeg, set_up: &[u8]) -> anyhow::Result<Self> {
        // The decoder does not take these from `set_up` for this kind of AAC.
        let options = [(c"ar", c"48000"), (c"ch_layout", c"stereo")];
        Decoder::open(
            ffmpeg,
            c"aac",
            &options,
            Some((AAC, set_up)),
            ptr::null_mut(),
        )
        .map(Self)
    }

    /// Samples from -1 to 1, left and right in turn.
    pub fn decode(&mut self, unit: &[u8]) -> anyhow::Result<Vec<f32>> {
        let Some(frame) = self.0.decode(&[unit], NO_PTS)?.pop() else {
            return Ok(Vec::new());
        };
        let raw = frame.get();
        let [left, right, ..] = raw.data;
        anyhow::ensure!(
            raw.format == FLTP && !left.is_null() && !right.is_null() && raw.nb_samples >= 0,
            "the Mac sent sound of another kind (format {})",
            raw.format
        );
        let [left, right] = [left, right].map(|side| {
            // SAFETY: Each plane of this format holds this many samples, aligned.
            unsafe { slice::from_raw_parts(side.cast::<f32>(), raw.nb_samples as usize) }
        });
        Ok(left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is tried from `first` on, if each route fails.
    fn order(first: Route) -> Vec<Route> {
        let mut tried = vec![first];
        while let Some(route) = next(tried[tried.len() - 1], &tried) {
            tried.push(route);
        }
        tried
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_tries_nvidia_then_vaapi_then_software() {
        let [nvidia, vaapi] = Route::CARDS;
        let software = Route::Software;
        assert_eq!([nvidia, vaapi], [Route::Nvidia, Route::Vaapi]);
        assert_eq!(order(nvidia), [nvidia, vaapi, software]);
        assert_eq!(order(vaapi), [vaapi, nvidia, software]);
        // A choice that was saved for another system.
        assert_eq!(order(Route::Intel), [Route::Intel, nvidia, vaapi, software]);
        assert_eq!(order(software), [software]);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn software_is_the_last_to_be_tried() {
        let [nvidia, intel, d3d11] = Route::CARDS;
        let software = Route::Software;
        assert_eq!(order(nvidia), [nvidia, intel, d3d11, software]);
        assert_eq!(order(intel), [intel, nvidia, d3d11, software]);
        assert_eq!(order(software), [software]);
    }

    #[test]
    fn frames_go_by_their_order_only_if_none_is_missing_or_extra() {
        assert_eq!(
            in_order(vec![7, 8], vec!['a', 'b']).unwrap(),
            [(7, 'a'), (8, 'b')]
        );
        for frames in [vec![], vec!['a'], vec!['a', 'b', 'c']] {
            assert!(in_order(vec![7, 8], frames).is_err());
        }
    }

    #[test]
    #[ignore = "needs FFmpeg"]
    fn software_decodes_both_built_in_samples() {
        assert!(Video::software_decodes(&library()));
    }

    #[cfg(not(windows))]
    #[test]
    fn why_ffmpeg_did_not_load_names_no_folder() {
        let folder = Path::new("/home/someone/ffmpeg");
        let why = format!("{:#}", without_paths(folder));
        assert_eq!(why, "FFmpeg 9 was not found");
    }

    #[test]
    #[ignore = "needs FFmpeg"]
    fn once_loaded_it_stays() {
        let first = Arc::downgrade(&FFmpeg::load().unwrap().0);
        let first = first.upgrade().expect("still loaded");
        assert!(Arc::ptr_eq(&first, &FFmpeg::load().unwrap().0));
        assert!(first.version.starts_with(&format!("libavcodec {CODEC}.")));
        assert!(first.version.contains(&format!(", libavutil {UTIL}.")));
    }

    fn library() -> FFmpeg {
        let named = std::env::var_os("FARPANE_FFMPEG");
        let usual = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/release/ffmpeg");
        FFmpeg::load_from(Path::new(&named.unwrap_or_else(|| usual.into()))).unwrap()
    }

    /// 20 strips of 5120 x 720 pixels, four for each frame. Only the first is a
    /// keyframe. Each comes with a tag.
    fn strips() -> Vec<(&'static [u8], i64)> {
        let stream = include_bytes!("../../farpane-session/tests/strips.hevc");
        pictures(stream).into_iter().zip(100..).collect()
    }

    /// The pictures of a stream that has one slice for each.
    fn pictures(stream: &[u8]) -> Vec<&[u8]> {
        let starts = stream.windows(4).enumerate();
        let starts = starts.filter(|(_, code)| *code == [0, 0, 0, 1]);
        // Settings and the like belong to the slice after them.
        let slices = starts.filter(|(at, _)| stream[at + 4] >> 1 < 32);
        let mut ends: Vec<usize> = slices.map(|(at, _)| at).collect();
        ends[0] = 0;
        ends.push(stream.len());
        let pictures = ends.windows(2).map(|ends| &stream[ends[0]..ends[1]]);
        pictures.collect()
    }

    /// One that takes NVIDIA's place and fails with the next picture. `others` have
    /// failed before.
    fn failing(ffmpeg: &FFmpeg, others: &[Route]) -> Video {
        let sound = [(c"ar", c"48000"), (c"ch_layout", c"stereo")];
        Video {
            decoder: Decoder::open(ffmpeg, c"aac", &sound, None, ptr::null_mut()).unwrap(),
            route: Route::Nvidia,
            spares: Arc::default(),
            held: 0,
            tried: [&[Route::Nvidia], others].concat(),
            fresh: false,
        }
    }

    fn all_from(video: &mut Video, strips: &[(&[u8], i64)]) -> Vec<(i64, Vec<Vec<u8>>)> {
        let mut out = video.decode_waiting(strips).unwrap();
        if video.holds_back() {
            out.extend(video.push_out().unwrap());
        }
        let pixels = |frame: &VideoFrame| {
            let rows = |plane| frame.rows(plane).collect::<Vec<_>>().concat();
            (0..3).map(rows).collect()
        };
        out.iter()
            .map(|(tag, frame)| (*tag, pixels(frame)))
            .collect()
    }

    /// The strips of a frame go into NVIDIA's decoder together, and no other takes
    /// them like that.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_decoder_that_fails_loses_no_strip_of_a_keyframe() {
        let ffmpeg = library();
        let strips = strips();
        assert_eq!(strips.len(), 20);
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let expected = all_from(&mut software, &strips[..8]);
        let tags: Vec<i64> = expected.iter().map(|(tag, _)| *tag).collect();
        assert_eq!(tags, (100..108).collect::<Vec<_>>());
        for others in [&[][..], &Route::CARDS[1..]] {
            let mut video = failing(&ffmpeg, others);
            let mut out = all_from(&mut video, &strips[..4]);
            assert_ne!(video.route(), Route::Nvidia);
            out.extend(all_from(&mut video, &strips[4..8]));
            assert!(out == expected, "{:?} after {others:?}", video.route());
        }
    }

    /// The next decoder has none of the pictures that these are made from. Software
    /// would show wrong ones without a word.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_decoder_that_takes_over_waits_for_a_keyframe() {
        let ffmpeg = library();
        let strips = strips();
        for others in [&[][..], &Route::CARDS[1..]] {
            // The next one has to take these strips, which are 4:4:4, and not every
            // card that VA-API finds does that.
            #[cfg(target_os = "linux")]
            if others.is_empty() {
                let next = Plan {
                    route: Route::Vaapi,
                    chroma: Chroma::Full,
                };
                if !next.works(&ffmpeg) {
                    continue;
                }
            }
            for count in [1, 4] {
                let mut video = failing(&ffmpeg, others);
                let next = &strips[4..4 + count];
                assert!(video.decode_waiting(next).is_err(), "{count}, {others:?}");
                let route = video.route();
                assert_ne!(route, Route::Nvidia);
                // It is there for the keyframe that follows.
                assert_eq!(all_from(&mut video, &strips[..4]).len(), 4);
                assert_eq!(video.route(), route);
            }
            // What comes before a keyframe is not needed.
            let mut video = failing(&ffmpeg, others);
            let mixed = [strips[6], strips[7], strips[0], strips[1]];
            let out = all_from(&mut video, &mixed);
            let tags: Vec<i64> = out.iter().map(|(tag, _)| *tag).collect();
            assert_eq!(tags, [100, 101]);
        }
    }

    /// Software gives fewer pictures than went in together, as NVIDIA's decoder
    /// might.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_decoder_that_leaves_out_strips_is_replaced() {
        let ffmpeg = library();
        let strips = strips();
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let expected = all_from(&mut software, &strips[..4]);
        assert_eq!(expected.len(), 4);
        for others in [&[][..], &Route::CARDS[1..]] {
            let mut video = Video {
                route: Route::Nvidia,
                tried: [&[Route::Nvidia], others].concat(),
                ..Video::in_software(&ffmpeg).unwrap()
            };
            let out = all_from(&mut video, &strips[..4]);
            assert_ne!(video.route(), Route::Nvidia);
            assert!(out == expected, "{:?} after {others:?}", video.route());
        }
    }

    /// Software takes one without a word and then shows nothing.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_new_decoder_waits_for_a_keyframe_with_all_settings() {
        let ffmpeg = library();
        let strips = strips();
        let (keyframe, tag) = strips[0];
        let starts = keyframe.windows(4).enumerate();
        let starts = starts.filter(|(_, code)| *code == [0, 0, 0, 1]);
        let mut ends: Vec<usize> = starts.map(|(at, _)| at).collect();
        ends.push(keyframe.len());
        let parts = ends.windows(2).map(|ends| &keyframe[ends[0]..ends[1]]);
        let parts: Vec<&[u8]> = parts.collect();
        for missing in [&[32][..], &[33], &[34], &[32, 33, 34]] {
            let there = |part: &&&[u8]| !missing.contains(&(part[4] >> 1));
            let bare: Vec<&[u8]> = parts.iter().filter(there).copied().collect();
            assert_eq!(bare.len(), parts.len() - missing.len());
            let bare = bare.concat();
            let mut without = strips[..4].to_vec();
            without[0] = (&bare, tag);
            for others in [&[][..], &Route::CARDS[1..]] {
                let mut video = failing(&ffmpeg, others);
                assert!(video.decode_waiting(&without).is_err(), "{missing:?}");
                let route = video.route();
                assert_ne!(route, Route::Nvidia);
                // That is no failure of the new one.
                assert!(video.decode_waiting(&without).is_err(), "{missing:?}");
                assert_eq!(video.route(), route);
                assert_eq!(all_from(&mut video, &strips[..4]).len(), 4);
                // Now it has them.
                assert_eq!(all_from(&mut video, &without).len(), 4);
            }
        }
    }

    /// Exactly the same pixels, as the other cards' decoders are held to.
    #[cfg(target_os = "linux")]
    fn gives_what_software_gives(route: Route) {
        let ffmpeg = library();
        let mut card = Video::on_route(&ffmpeg, route).unwrap();
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let sample = pictures(SAMPLE_420);
        assert_eq!(sample.len(), 2);
        let [by_card, by_software] = [&mut card, &mut software].map(|video| {
            let mut frames = Vec::new();
            // The sample lets a decoder keep pictures back for reordering, so it
            // goes in several times over.
            for (tag, picture) in (0..).zip(sample.iter().cycle().take(8)) {
                frames.extend(video.decode_tagged(picture, tag).unwrap());
            }
            if video.holds_back() {
                frames.extend(video.push_out().unwrap());
            }
            let pixels = |(_, frame): &(i64, VideoFrame)| {
                assert_eq!((frame.size(), frame.chroma()), ((256, 256), Chroma::Half));
                [0, 1, 2].map(|plane| frame.rows(plane).collect::<Vec<_>>().concat())
            };
            frames.iter().map(pixels).collect::<Vec<_>>()
        });
        assert_eq!(card.route(), route, "it fell back");
        println!(
            "{route:?} on {}: {} pictures, {} in software",
            route.card().unwrap_or_default(),
            by_card.len(),
            by_software.len()
        );
        // They come out in the same order, so those that both gave stand side by side.
        let both = by_card.len().min(by_software.len());
        assert!(both >= 4, "only {both}");
        assert!(by_card[..both] == by_software[..both]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs FFmpeg and Intel or AMD graphics that decodes HEVC through VA-API"]
    fn vaapi_4_2_0_gives_the_same_pixels_as_software() {
        gives_what_software_gives(Route::Vaapi);
        let plan = Plan::new(&library(), Some(Route::Vaapi));
        assert_eq!(plan.route, Route::Vaapi);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs FFmpeg and an NVIDIA card"]
    fn nvidia_4_2_0_gives_the_same_pixels_as_software_on_linux() {
        gives_what_software_gives(Route::Nvidia);
    }

    /// Every picture builds on the one before it, so none may be left out inside.
    #[test]
    #[ignore = "needs FFmpeg and a graphics card that decodes HEVC in 4:2:0"]
    fn a_card_that_catches_up_gives_only_the_newest_picture() {
        let ffmpeg = library();
        // 4:2:0, which every card decodes, and in an order that holds none back.
        let stream = include_bytes!("../tests/moving_420.hevc");
        let sent: Vec<_> = pictures(stream).into_iter().zip(100..).collect();
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let all = all_from(&mut software, &sent);
        assert_eq!(all.len(), sent.len());
        let mut tried = 0;
        // A session never has D3D11 catch up.
        for route in Route::CARDS
            .into_iter()
            .filter(|route| *route != Route::D3D11)
        {
            let Ok(mut card) = Video::on_route(&ffmpeg, route) else {
                println!("no {route:?} here");
                continue;
            };
            let first = card.decode_latest(&sent[..1]).unwrap();
            assert_eq!((first.len(), first[0].0), (1, sent[0].1), "{route:?}");
            for batch in sent[1..].chunks(3) {
                let newest = card.decode_latest(batch).unwrap();
                let tag = batch.last().unwrap().1;
                assert_eq!((newest.len(), newest[0].0), (1, tag), "{route:?}");
                let expected = &all.iter().find(|(of, _)| *of == tag).unwrap().1;
                let same = (0..3).all(|plane| {
                    let rows = newest[0].1.rows(plane).collect::<Vec<_>>();
                    rows.concat() == expected[plane]
                });
                assert!(same, "{route:?}, the picture {tag}");
            }
            assert_eq!(card.route(), route, "it fell back");
            tried += 1;
        }
        assert!(tried > 0, "no card was tried");
    }

    /// Software inside the route would be slow without a word.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs FFmpeg and VA-API graphics that decodes HEVC, but not in 4:4:4"]
    fn vaapi_fails_on_what_the_card_cannot_decode() {
        let ffmpeg = library();
        let mut video = Video::on_route(&ffmpeg, Route::Vaapi).unwrap();
        let decoded = video.decoder.decode(&[SAMPLE_444, &NEXT_PICTURE], 0);
        let error = decoded.map(|frames| frames.len()).unwrap_err();
        println!("{error:#}");
        let mut video = Video::on_route(&ffmpeg, Route::Vaapi).unwrap();
        for _ in 0..2 * HELD_BACK {
            video.decode(SAMPLE_444).unwrap();
        }
        assert_ne!(video.route(), Route::Vaapi);
    }

    /// PCs without Intel graphics once looked for them forever.
    #[test]
    fn a_vendor_that_is_not_here_is_not_found() {
        assert_eq!(adapter_index(0xffff_ffff), None);
        for adapter in adapters() {
            assert!(adapter_index(adapter.vendor).is_some());
        }
    }
}
