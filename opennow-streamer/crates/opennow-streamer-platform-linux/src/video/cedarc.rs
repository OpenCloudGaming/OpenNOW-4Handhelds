//! Allwinner CedarX (`libcedarc` / `libvdecoder`) hardware video decoder.
//!
//! Dynamically loads `libvdecoder.so` and its CedarC dependencies at runtime via
//! `dlopen(..., RTLD_GLOBAL)` so non-Allwinner systems keep working with zero
//! link-time coupling. Decoded NV12 pictures are exported as zero-copy
//! DMA-BUFs for `frame_producer::gles` whenever `nBufFd` (or `get_fd_by_vir`)
//! provides a valid file descriptor, with CPU plane copy as fallback.

use std::ffi::{CString, c_char, c_void};
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};

use libloading::os::unix::Library as UnixLibrary;

#[path = "cedarc_ffi.rs"]
pub mod ffi;
use ffi::*;

use super::VideoDecoder;
use crate::{
    ChromaLocation, ColorMatrix, ColorRange, ColorTransfer, DecodedVideoFrame, DmaBufFrame,
    DmaBufLayer, DmaBufObject, DmaBufPlane, EncodedVideoFrame, Error, FramePlane, PixelFormat,
    Result, StreamFormat, Subsystem, VideoCodec,
};

const CEDAR_DEV_PATH: &str = "/dev/cedar_dev";

type FnAddVdPlugin = unsafe extern "C" fn();
type FnAddVdPluginSingle = unsafe extern "C" fn(*mut c_char);
type FnCreateVideoDecoder = unsafe extern "C" fn() -> *mut CedarVideoDecoder;
type FnDestroyVideoDecoder = unsafe extern "C" fn(*mut CedarVideoDecoder);
type FnInitializeVideoDecoder = unsafe extern "C" fn(
    *mut CedarVideoDecoder,
    *mut CedarVideoStreamInfo,
    *mut CedarVConfig,
) -> i32;
type FnResetVideoDecoder = unsafe extern "C" fn(*mut CedarVideoDecoder);
type FnDecodeVideoStream =
    unsafe extern "C" fn(*mut CedarVideoDecoder, i32, i32, i32, i64) -> i32;
type FnRequestVideoStreamBuffer = unsafe extern "C" fn(
    *mut CedarVideoDecoder,
    i32,
    *mut *mut c_char,
    *mut i32,
    *mut *mut c_char,
    *mut i32,
    i32,
) -> i32;
type FnSubmitVideoStreamData =
    unsafe extern "C" fn(*mut CedarVideoDecoder, *mut CedarVideoStreamDataInfo, i32) -> i32;
type FnRequestPicture = unsafe extern "C" fn(*mut CedarVideoDecoder, i32) -> *mut CedarVideoPicture;
type FnReturnPicture =
    unsafe extern "C" fn(*mut CedarVideoDecoder, *mut CedarVideoPicture) -> i32;
type FnGetVideoStreamInfo =
    unsafe extern "C" fn(*mut CedarVideoDecoder, *mut CedarVideoStreamInfo) -> i32;
type FnValidPictureNum = unsafe extern "C" fn(*mut CedarVideoDecoder, i32) -> i32;
type FnMemAdapterGetOpsS = unsafe extern "C" fn() -> *mut ScMemOpsS;

#[allow(dead_code)]
pub struct CedarLibrary {
    _libs: Vec<UnixLibrary>,
    pub add_vd_plugin: Option<FnAddVdPlugin>,
    pub add_vd_plugin_single: Option<FnAddVdPluginSingle>,
    pub create_video_decoder: FnCreateVideoDecoder,
    pub destroy_video_decoder: FnDestroyVideoDecoder,
    pub initialize_video_decoder: FnInitializeVideoDecoder,
    pub reset_video_decoder: FnResetVideoDecoder,
    pub decode_video_stream: FnDecodeVideoStream,
    pub request_video_stream_buffer: FnRequestVideoStreamBuffer,
    pub submit_video_stream_data: FnSubmitVideoStreamData,
    pub request_picture: FnRequestPicture,
    pub return_picture: FnReturnPicture,
    pub get_video_stream_info: Option<FnGetVideoStreamInfo>,
    pub valid_picture_num: Option<FnValidPictureNum>,
    pub mem_adapter_get_ops_s: Option<FnMemAdapterGetOpsS>,
}

// SAFETY: Resolved function pointers live in process-wide `dlopen`'d libraries
// retained in `_libs` for the lifetime of the `Arc<CedarLibrary>`.
unsafe impl Send for CedarLibrary {}
unsafe impl Sync for CedarLibrary {}

impl CedarLibrary {
    pub fn load() -> std::result::Result<Arc<Self>, String> {
        static LOADED: OnceLock<std::result::Result<Arc<CedarLibrary>, String>> = OnceLock::new();
        LOADED.get_or_init(Self::load_uncached).clone()
    }

    fn load_uncached() -> std::result::Result<Arc<Self>, String> {
        let mut loaded_libs = Vec::new();
        let mut mem_adapter_lib: Option<UnixLibrary> = None;
        let mut vdecoder_lib: Option<UnixLibrary> = None;
        let mut last_vdecoder_err = None;

        // Open dependency libraries with RTLD_GLOBAL so libvdecoder's internal
        // codec plugins resolve symbols from libcdc_base/libMemAdapter/libVE.
        for name in [
            "libcdc_base.so",
            "libMemAdapter.so",
            "libVE.so",
            "libsbm.so",
            "libfbm.so",
            "libvideoengine.so",
        ] {
            if let Ok(lib) = open_global_lib(name) {
                if name == "libMemAdapter.so" {
                    mem_adapter_lib = Some(lib);
                } else {
                    loaded_libs.push(lib);
                }
            }
        }

        match open_global_lib("libvdecoder.so") {
            Ok(lib) => vdecoder_lib = Some(lib),
            Err(err) => last_vdecoder_err = Some(err),
        }

        let Some(vdecoder) = vdecoder_lib else {
            return Err(format!(
                "failed to load libvdecoder.so: {}",
                last_vdecoder_err.unwrap_or_else(|| "library not found".to_owned())
            ));
        };

        let mem_adapter_get_ops_s = mem_adapter_lib.as_ref().and_then(|lib| unsafe {
            lib.get::<FnMemAdapterGetOpsS>(b"MemAdapterGetOpsS\0")
                .ok()
                .map(|sym| *sym)
        });
        if let Some(lib) = mem_adapter_lib {
            loaded_libs.push(lib);
        }

        let add_vd_plugin = unsafe {
            vdecoder
                .get::<FnAddVdPlugin>(b"AddVDPlugin\0")
                .ok()
                .map(|sym| *sym)
        };
        let add_vd_plugin_single = unsafe {
            vdecoder
                .get::<FnAddVdPluginSingle>(b"AddVDPluginSingle\0")
                .ok()
                .map(|sym| *sym)
        };

        let create_video_decoder = unsafe {
            *vdecoder
                .get::<FnCreateVideoDecoder>(b"CreateVideoDecoder\0")
                .map_err(|e| format!("missing CreateVideoDecoder: {e}"))?
        };
        let destroy_video_decoder = unsafe {
            *vdecoder
                .get::<FnDestroyVideoDecoder>(b"DestroyVideoDecoder\0")
                .map_err(|e| format!("missing DestroyVideoDecoder: {e}"))?
        };
        let initialize_video_decoder = unsafe {
            *vdecoder
                .get::<FnInitializeVideoDecoder>(b"InitializeVideoDecoder\0")
                .map_err(|e| format!("missing InitializeVideoDecoder: {e}"))?
        };
        let reset_video_decoder = unsafe {
            *vdecoder
                .get::<FnResetVideoDecoder>(b"ResetVideoDecoder\0")
                .map_err(|e| format!("missing ResetVideoDecoder: {e}"))?
        };
        let decode_video_stream = unsafe {
            *vdecoder
                .get::<FnDecodeVideoStream>(b"DecodeVideoStream\0")
                .map_err(|e| format!("missing DecodeVideoStream: {e}"))?
        };
        let request_video_stream_buffer = unsafe {
            *vdecoder
                .get::<FnRequestVideoStreamBuffer>(b"RequestVideoStreamBuffer\0")
                .map_err(|e| format!("missing RequestVideoStreamBuffer: {e}"))?
        };
        let submit_video_stream_data = unsafe {
            *vdecoder
                .get::<FnSubmitVideoStreamData>(b"SubmitVideoStreamData\0")
                .map_err(|e| format!("missing SubmitVideoStreamData: {e}"))?
        };
        let request_picture = unsafe {
            *vdecoder
                .get::<FnRequestPicture>(b"RequestPicture\0")
                .map_err(|e| format!("missing RequestPicture: {e}"))?
        };
        let return_picture = unsafe {
            *vdecoder
                .get::<FnReturnPicture>(b"ReturnPicture\0")
                .map_err(|e| format!("missing ReturnPicture: {e}"))?
        };
        let get_video_stream_info = unsafe {
            vdecoder
                .get::<FnGetVideoStreamInfo>(b"GetVideoStreamInfo\0")
                .ok()
                .map(|sym| *sym)
        };
        let valid_picture_num = unsafe {
            vdecoder
                .get::<FnValidPictureNum>(b"ValidPictureNum\0")
                .ok()
                .map(|sym| *sym)
        };

        loaded_libs.push(vdecoder);

        static PLUGIN_INIT: Once = Once::new();
        PLUGIN_INIT.call_once(|| {
            let mut loaded_single = false;
            if let Some(add_single) = add_vd_plugin_single {
                for base in ["libawh264.so", "libawh265.so"] {
                    for dir in ["/usr/lib", "/usr/lib64", "/usr/trimui/lib"] {
                        let full = format!("{dir}/{base}");
                        if Path::new(&full).exists() {
                            if let Ok(c_path) = CString::new(full) {
                                unsafe { add_single(c_path.as_ptr().cast_mut()) };
                                loaded_single = true;
                            }
                            break;
                        }
                    }
                }
            }
            if !loaded_single {
                if let Some(add_plugin) = add_vd_plugin {
                    unsafe { add_plugin() };
                }
            }
        });

        eprintln!("stream: loaded Allwinner CedarX libvdecoder");
        Ok(Arc::new(Self {
            _libs: loaded_libs,
            add_vd_plugin,
            add_vd_plugin_single,
            create_video_decoder,
            destroy_video_decoder,
            initialize_video_decoder,
            reset_video_decoder,
            decode_video_stream,
            request_video_stream_buffer,
            submit_video_stream_data,
            request_picture,
            return_picture,
            get_video_stream_info,
            valid_picture_num,
            mem_adapter_get_ops_s,
        }))
    }
}

fn open_global_lib(name: &str) -> std::result::Result<UnixLibrary, String> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::fs::read_link("/proc/self/exe") {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name).to_string_lossy().into_owned());
        }
    }
    candidates.extend([
        name.to_owned(),
        format!("/usr/lib/{name}"),
        format!("/usr/lib64/{name}"),
        format!("/lib/{name}"),
        format!("/usr/trimui/lib/{name}"),
    ]);
    let flags = libc::RTLD_NOW | libc::RTLD_GLOBAL;
    let mut last_err = None;
    for candidate in &candidates {
        match unsafe { UnixLibrary::open(Some(candidate), flags) } {
            Ok(lib) => return Ok(lib),
            Err(err) => last_err = Some(format!("{candidate}: {err}")),
        }
    }
    Err(last_err.unwrap_or_else(|| format!("{name}: not found")))
}

pub(crate) fn probe_cedarc(codec: VideoCodec) -> std::result::Result<String, String> {
    if !matches!(codec, VideoCodec::H264 | VideoCodec::H265) {
        return Err(format!(
            "Allwinner CedarX does not support {} decode",
            codec.label()
        ));
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(CEDAR_DEV_PATH)
        .map_err(|err| format!("{CEDAR_DEV_PATH} unavailable: {err}"))?;
    let _lib = CedarLibrary::load()?;
    Ok(format!(
        "Allwinner CedarX ({}) via {CEDAR_DEV_PATH}",
        codec.label()
    ))
}

static ACTIVE_DECODERS: AtomicUsize = AtomicUsize::new(0);
static SUBMIT_SEQ: AtomicU32 = AtomicU32::new(0);

fn wake_sbm() {
    SUBMIT_SEQ.fetch_add(1, Ordering::SeqCst);
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            (&raw const SUBMIT_SEQ).cast::<c_void>(),
            libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
            i32::MAX,
            std::ptr::null::<libc::timespec>(),
            std::ptr::null::<c_void>(),
            0,
        );
    }
}

fn sem_wait_eintr(sem: *mut libc::sem_t) -> i32 {
    loop {
        if unsafe { libc::sem_wait(sem) } == 0 {
            return 0;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return -1;
        }
    }
}

fn sem_timedwait_ms(sem: *mut libc::sem_t, time_ms: i64) -> i32 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) } != 0 {
        return -1;
    }
    let add_sec = time_ms / 1000;
    let add_nsec = (time_ms % 1000) * 1_000_000;
    let total_nsec = ts.tv_nsec as i64 + add_nsec;
    ts.tv_sec += (add_sec + total_nsec / 1_000_000_000) as libc::time_t;
    ts.tv_nsec = (total_nsec % 1_000_000_000) as libc::c_long;
    loop {
        if unsafe { libc::sem_timedwait(sem, &ts) } == 0 {
            return 0;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return -1;
        }
    }
}

/// Replaces CedarC's 20 ms `SemTimedWait` poll in `libsbm.so` with an
/// immediate futex wake on `SubmitVideoStreamData` when a `CedarDecoder` is active.
///
/// # Safety
///
/// `sem` must be either null or a valid `sem_t*` passed by `libcedarc`.
pub unsafe fn cedarc_sem_timed_wait(sem: *mut c_void, time_ms: i64) -> i32 {
    if sem.is_null() {
        return -1;
    }
    let sem_ptr = sem.cast::<libc::sem_t>();
    if ACTIVE_DECODERS.load(Ordering::Acquire) == 0 {
        if time_ms == -1 {
            return sem_wait_eintr(sem_ptr);
        }
        if time_ms <= 0 {
            return if unsafe { libc::sem_trywait(sem_ptr) } == 0 {
                0
            } else {
                -1
            };
        }
        return sem_timedwait_ms(sem_ptr, time_ms);
    }

    if unsafe { libc::sem_trywait(sem_ptr) } == 0 {
        return 0;
    }
    if std::io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN)
        || time_ms < -1
        || time_ms == 0
    {
        return -1;
    }
    if time_ms == -1 {
        return sem_wait_eintr(sem_ptr);
    }
    if time_ms <= 50 {
        let seq = SUBMIT_SEQ.load(Ordering::SeqCst);
        let rel_ts = libc::timespec {
            tv_sec: (time_ms / 1000) as libc::time_t,
            tv_nsec: ((time_ms % 1000) * 1_000_000) as libc::c_long,
        };
        unsafe {
            libc::syscall(
                libc::SYS_futex,
                (&raw const SUBMIT_SEQ).cast::<c_void>(),
                libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG,
                seq,
                &raw const rel_ts,
                std::ptr::null::<c_void>(),
                0,
            );
        }
        return if unsafe { libc::sem_trywait(sem_ptr) } == 0 {
            0
        } else {
            -1
        };
    }
    sem_timedwait_ms(sem_ptr, time_ms)
}

struct CedarDecoderHandle {
    lib: Arc<CedarLibrary>,
    decoder: *mut CedarVideoDecoder,
    memops: Option<*mut ScMemOpsS>,
    return_lock: Mutex<()>,
}

// SAFETY: `decoder` and `memops` are owned by `CedarDecoderHandle`, protected
// on `ReturnPicture` by `return_lock`, and destroyed only on final `Arc` drop.
unsafe impl Send for CedarDecoderHandle {}
unsafe impl Sync for CedarDecoderHandle {}

impl Drop for CedarDecoderHandle {
    fn drop(&mut self) {
        if !self.decoder.is_null() {
            unsafe { (self.lib.destroy_video_decoder)(self.decoder) };
            self.decoder = std::ptr::null_mut();
            ACTIVE_DECODERS.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Keeps a CedarC picture alive in FBM until the GPU has finished sampling its DMA-BUF.
struct HeldCedarPicture {
    handle: Arc<CedarDecoderHandle>,
    picture: *mut CedarVideoPicture,
    fd: i32,
}

unsafe impl Send for HeldCedarPicture {}
unsafe impl Sync for HeldCedarPicture {}

impl Drop for HeldCedarPicture {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
        if !self.picture.is_null() {
            let _guard = self.handle.return_lock.lock();
            unsafe { (self.handle.lib.return_picture)(self.handle.decoder, self.picture) };
            self.picture = std::ptr::null_mut();
        }
    }
}

pub(crate) struct CedarDecoder {
    handle: Arc<CedarDecoderHandle>,
    codec: VideoCodec,
    format: StreamFormat,
    pending_format_change: Option<StreamFormat>,
    consecutive_decode_errors: u32,
    skipped_frames: u64,
    logged_backpressure: bool,
}

// SAFETY: `CedarDecoder` is driven from a single video decode thread in `session.rs`,
// while shared picture returns synchronize through `CedarDecoderHandle::return_lock`.
unsafe impl Send for CedarDecoder {}

impl CedarDecoder {
    pub(crate) fn open(format: StreamFormat, codec: VideoCodec) -> Result<Self> {
        format.validate()?;
        let cedar_codec = match codec {
            VideoCodec::H264 => VIDEO_CODEC_FORMAT_H264,
            VideoCodec::H265 => VIDEO_CODEC_FORMAT_H265,
            VideoCodec::Av1 => {
                return Err(Error::unavailable(
                    Subsystem::V4l2,
                    "Allwinner CedarX supports H.264 and H.265 only",
                ));
            }
        };

        OpenOptions::new()
            .read(true)
            .write(true)
            .open(CEDAR_DEV_PATH)
            .map_err(|err| {
                Error::unavailable(
                    Subsystem::V4l2,
                    format!("{CEDAR_DEV_PATH} unavailable: {err}"),
                )
            })?;

        let lib = CedarLibrary::load().map_err(|err| Error::unavailable(Subsystem::V4l2, err))?;
        let decoder = unsafe { (lib.create_video_decoder)() };
        if decoder.is_null() {
            return Err(Error::backend(
                Subsystem::V4l2,
                "CreateVideoDecoder returned null",
            ));
        }

        let mut stream_info = CedarVideoStreamInfo {
            e_codec_format: cedar_codec,
            n_width: format.width as i32,
            n_height: format.height as i32,
            b_is_frame_package: 1,
            ..Default::default()
        };
        let mut vconfig = CedarVConfig {
            e_output_pixel_format: PIXEL_FORMAT_NV12,
            b_no_b_frames: 1,
            b_disable_3d: 1,
            b_disp_error_frame: 1,
            n_vbv_buffer_size: 4 * 1024 * 1024,
            n_frame_buffer_num: 4,
            n_de_interlace_holding_frame_buffer_num: 0,
            n_display_holding_frame_buffer_num: 0,
            n_decode_smooth_frame_buffer_num: 0,
            e_ctl_iptv_mode: 2,
            common_config_flag: 1,
            n_align_stride: 16,
            ..Default::default()
        };

        let init_ret =
            unsafe { (lib.initialize_video_decoder)(decoder, &mut stream_info, &mut vconfig) };
        if init_ret < 0 {
            unsafe { (lib.destroy_video_decoder)(decoder) };
            return Err(Error::backend(
                Subsystem::V4l2,
                format!("InitializeVideoDecoder failed ({init_ret})"),
            ));
        }
        ACTIVE_DECODERS.fetch_add(1, Ordering::AcqRel);

        let memops = if !vconfig.memops.is_null() {
            Some(vconfig.memops)
        } else if let Some(get_ops) = lib.mem_adapter_get_ops_s {
            let ops = unsafe { get_ops() };
            (!ops.is_null()).then_some(ops)
        } else {
            None
        };

        eprintln!(
            "stream: Allwinner CedarX {}x{} {} decoder opened",
            format.width,
            format.height,
            codec.label()
        );

        Ok(Self {
            handle: Arc::new(CedarDecoderHandle {
                lib,
                decoder,
                memops,
                return_lock: Mutex::new(()),
            }),
            codec,
            format,
            pending_format_change: None,
            consecutive_decode_errors: 0,
            skipped_frames: 0,
            logged_backpressure: false,
        })
    }

    fn return_picture(&self, picture: *mut CedarVideoPicture) {
        if picture.is_null() {
            return;
        }
        let _guard = self.handle.return_lock.lock();
        unsafe { (self.handle.lib.return_picture)(self.handle.decoder, picture) };
    }

    fn submit_access_unit(&mut self, data: &[u8], pts_us: i64) -> Result<bool> {
        if data.is_empty() {
            return Ok(true);
        }
        let len = i32::try_from(data.len()).map_err(|_| {
            Error::InvalidFormat("encoded video frame exceeds CedarC i32 buffer size".to_owned())
        })?;
        let mut buf: *mut c_char = std::ptr::null_mut();
        let mut buf_size: i32 = 0;
        let mut ring_buf: *mut c_char = std::ptr::null_mut();
        let mut ring_size: i32 = 0;

        let req_ret = unsafe {
            (self.handle.lib.request_video_stream_buffer)(
                self.handle.decoder,
                len,
                &mut buf,
                &mut buf_size,
                &mut ring_buf,
                &mut ring_size,
                0,
            )
        };
        if req_ret != 0 || buf.is_null() || buf_size < 0 || ring_size < 0 {
            return Ok(false);
        }

        let first = buf_size as usize;
        let second = ring_size as usize;
        if first.saturating_add(second) < data.len() {
            return Ok(false);
        }

        let first_copy = data.len().min(first);
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), buf.cast::<u8>(), first_copy);
        }
        if first_copy < data.len() {
            if ring_buf.is_null() {
                return Ok(false);
            }
            let remaining = data.len() - first_copy;
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data[first_copy..].as_ptr(),
                    ring_buf.cast::<u8>(),
                    remaining,
                );
            }
        }

        let mut info = CedarVideoStreamDataInfo {
            p_data: buf,
            n_length: len,
            n_pts: pts_us,
            n_pcr: pts_us,
            b_is_first_part: 1,
            b_is_last_part: 1,
            b_valid: 1,
            ..Default::default()
        };

        let sub_ret =
            unsafe { (self.handle.lib.submit_video_stream_data)(self.handle.decoder, &mut info, 0) };
        if sub_ret != 0 {
            return Err(Error::backend(
                Subsystem::V4l2,
                format!("SubmitVideoStreamData failed ({sub_ret})"),
            ));
        }
        wake_sbm();
        Ok(true)
    }

    fn drain_ready_pictures(&mut self) -> Option<ReleasedCedarPicture> {
        let mut latest: Option<ReleasedCedarPicture> = None;
        loop {
            let pic = unsafe { (self.handle.lib.request_picture)(self.handle.decoder, 0) };
            if pic.is_null() {
                break;
            }
            let picture = unsafe { &*pic };
            let (width, height) = visible_dimensions(picture);
            if width < 2 || height < 2 || height % 2 != 0 {
                self.return_picture(pic);
                self.note_skip("invalid dimensions");
                continue;
            }

            if picture.b_frame_error_flag != 0 {
                self.return_picture(pic);
                self.note_skip("corrupt frame");
                continue;
            }

            if width as u32 != self.format.width || height as u32 != self.format.height {
                self.format.width = width as u32;
                self.format.height = height as u32;
                self.pending_format_change = Some(self.format);
            }

            let hor_stride = (picture.n_line_stride.max(0) as usize).max(width);
            let (uv_offset, ver_stride) = picture_layout(picture, width, height, hor_stride);
            let pts = picture.n_pts;

            if !prefer_cpu_copy() {
                if let Some(exported) = export_dmabuf(
                    Arc::clone(&self.handle),
                    pic,
                    picture,
                    width,
                    height,
                    hor_stride,
                    ver_stride,
                    uv_offset,
                    pts,
                ) {
                    if let Some(superseded) = latest.replace(exported) {
                        drop(superseded);
                    }
                    continue;
                }
            }

            let copied = copy_picture_planes(picture, width, height, hor_stride, ver_stride, uv_offset, pts);
            self.return_picture(pic);
            match copied {
                Some(frame) => {
                    latest = Some(frame);
                }
                None => {
                    self.note_skip("unreadable picture buffer");
                }
            }
        }
        latest
    }

    fn drive_decoder(&mut self, pts_us: i64, wait_for_sbm: bool) -> Result<Option<ReleasedCedarPicture>> {
        let mut latest = None;
        let mut empty_waits = 0u32;
        for _ in 0..32 {
            let ret = unsafe {
                (self.handle.lib.decode_video_stream)(self.handle.decoder, 0, 0, 0, pts_us)
            };
            match ret {
                VDECODE_RESULT_OK
                | VDECODE_RESULT_FRAME_DECODED
                | VDECODE_RESULT_KEYFRAME_DECODED
                | VDECODE_RESULT_CONTINUE
                | VDECODE_RESULT_RESOLUTION_CHANGE => {
                    self.consecutive_decode_errors = 0;
                    if let Some(pic) = self.drain_ready_pictures() {
                        latest = Some(pic);
                    }
                }
                VDECODE_RESULT_NO_FRAME_BUFFER => {
                    if let Some(pic) = self.drain_ready_pictures() {
                        latest = Some(pic);
                    } else {
                        break;
                    }
                }
                VDECODE_RESULT_NO_BITSTREAM => {
                    if let Some(pic) = self.drain_ready_pictures() {
                        latest = Some(pic);
                    }
                    if wait_for_sbm && latest.is_none() && empty_waits < 4 {
                        empty_waits += 1;
                        std::thread::sleep(std::time::Duration::from_micros(300));
                        continue;
                    }
                    break;
                }
                VDECODE_RESULT_UNSUPPORTED => {
                    return Err(Error::backend(
                        Subsystem::V4l2,
                        format!(
                            "Allwinner CedarX reported unsupported {} bitstream",
                            self.codec.label()
                        ),
                    ));
                }
                other => {
                    self.consecutive_decode_errors += 1;
                    if self.consecutive_decode_errors > 30 {
                        return Err(Error::backend(
                            Subsystem::V4l2,
                            format!("DecodeVideoStream failed repeatedly ({other})"),
                        ));
                    }
                    break;
                }
            }
        }
        if let Some(pic) = self.drain_ready_pictures() {
            latest = Some(pic);
        }
        Ok(latest)
    }

    fn note_skip(&mut self, reason: &str) {
        self.skipped_frames = self.skipped_frames.saturating_add(1);
        if self.skipped_frames == 1 || self.skipped_frames == 30 || self.skipped_frames % 300 == 0
        {
            eprintln!(
                "stream: CedarX skipped a picture ({reason}); total skipped {}",
                self.skipped_frames
            );
        }
    }

    fn present(
        base_format: StreamFormat,
        picture: ReleasedCedarPicture,
    ) -> Option<DecodedVideoFrame> {
        let ReleasedCedarPicture {
            backing,
            width,
            height,
            pts,
        } = picture;
        let (planes, dmabuf, zero_copy) = match backing {
            CedarBacking::Exported(dmabuf) => (Vec::new(), Some(dmabuf), true),
            CedarBacking::Copied(planes) => (planes, None, false),
        };
        static LOGGED_PATH: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if LOGGED_PATH
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_ok()
        {
            if zero_copy {
                eprintln!(
                    "stream: CedarX {width}x{height} NV12 DMA-BUF stays on GPU (zero-copy EGLImage)"
                );
            } else {
                eprintln!(
                    "stream: CedarX {width}x{height} copied to CPU NV12 planes (no DMA-BUF fd)"
                );
            }
        }
        Some(DecodedVideoFrame {
            format: StreamFormat {
                width: width as u32,
                height: height as u32,
                pixel_format: PixelFormat::Nv12,
                color_range: ColorRange::Limited,
                color_matrix: ColorMatrix::Bt709,
                color_transfer: ColorTransfer::Sdr,
                color_primaries: base_format.color_primaries,
                chroma_location: ChromaLocation::Left,
            },
            planes,
            dmabuf,
            vulkan: None,
            timestamp_us: if pts > 0 { pts as u64 } else { 0 },
        })
    }
}

impl VideoDecoder for CedarDecoder {
    fn decode(&mut self, frame: &EncodedVideoFrame) -> Result<Vec<DecodedVideoFrame>> {
        let mut latest = self.drain_ready_pictures();
        let pts_us = frame.timestamp_us as i64;
        let mut accepted = false;
        for attempt in 0..32 {
            if let Some(pic) = self.drain_ready_pictures() {
                latest = Some(pic);
            }
            accepted = self.submit_access_unit(frame.data.as_ref(), pts_us)?;
            if accepted {
                break;
            }
            if let Some(pic) = self.drive_decoder(pts_us, false)? {
                latest = Some(pic);
            }
            if attempt + 1 < 32 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        if !accepted {
            if !self.logged_backpressure {
                self.logged_backpressure = true;
                eprintln!("stream: CedarX SBM input stayed full after draining pictures");
            }
            return Err(Error::ReferenceLost {
                subsystem: Subsystem::V4l2,
                reason: "CedarX SBM did not accept access unit".into(),
            });
        }

        if let Some(pic) = self.drive_decoder(pts_us, true)? {
            latest = Some(pic);
        }
        let format = self.format;
        Ok(latest
            .and_then(|pic| Self::present(format, pic))
            .into_iter()
            .collect())
    }

    fn poll(&mut self) -> Result<Vec<DecodedVideoFrame>> {
        let latest = self.drive_decoder(0, false)?;
        let format = self.format;
        Ok(latest
            .and_then(|pic| Self::present(format, pic))
            .into_iter()
            .collect())
    }

    fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>> {
        let latest = self.drain_ready_pictures();
        unsafe { (self.handle.lib.reset_video_decoder)(self.handle.decoder) };
        let format = self.format;
        Ok(latest
            .and_then(|pic| Self::present(format, pic))
            .into_iter()
            .collect())
    }

    fn take_format_change(&mut self) -> Option<StreamFormat> {
        self.pending_format_change.take()
    }
}

enum CedarBacking {
    Exported(Arc<DmaBufFrame>),
    Copied(Vec<FramePlane>),
}

struct ReleasedCedarPicture {
    backing: CedarBacking,
    width: usize,
    height: usize,
    pts: i64,
}

fn prefer_cpu_copy() -> bool {
    std::env::var_os("OPENNOW_CEDARC_COPY").is_some_and(|v| v == "1")
}

fn visible_dimensions(pic: &CedarVideoPicture) -> (usize, usize) {
    let crop_w = pic.n_right_offset - pic.n_left_offset;
    let crop_h = pic.n_bottom_offset - pic.n_top_offset;
    let width = if crop_w > 0 && crop_w <= pic.n_width {
        crop_w as usize
    } else {
        pic.n_width.max(0) as usize
    };
    let height = if crop_h > 0 && crop_h <= pic.n_height {
        crop_h as usize
    } else {
        pic.n_height.max(0) as usize
    };
    (width & !1, height & !1)
}

fn picture_layout(
    pic: &CedarVideoPicture,
    width: usize,
    height: usize,
    hor_stride: usize,
) -> (usize, usize) {
    let coded_h = (pic.n_height.max(0) as usize).max(height);
    let default_ver_stride = coded_h.next_multiple_of(16);
    if !pic.p_data0.is_null() && !pic.p_data1.is_null() {
        let p0 = pic.p_data0 as usize;
        let p1 = pic.p_data1 as usize;
        if let Some(delta) = p1.checked_sub(p0) {
            if delta >= hor_stride.saturating_mul(height) && hor_stride > 0 {
                let ver_stride = (delta / hor_stride).max(height);
                return (delta, ver_stride);
            }
        }
    }
    let _ = width;
    (hor_stride.saturating_mul(default_ver_stride), default_ver_stride)
}

fn picture_dmabuf_fd(handle: &CedarDecoderHandle, pic: &CedarVideoPicture) -> i32 {
    if pic.n_buf_fd > 0 {
        return pic.n_buf_fd;
    }
    if let Some(memops) = handle.memops {
        if !pic.p_data0.is_null() {
            if let Some(get_fd) = unsafe { (*memops).get_fd_by_vir } {
                let fd = unsafe { get_fd(pic.p_data0.cast()) };
                if fd > 0 {
                    return fd;
                }
            }
        }
    }
    -1
}

#[allow(clippy::too_many_arguments)]
fn export_dmabuf(
    handle: Arc<CedarDecoderHandle>,
    raw_pic: *mut CedarVideoPicture,
    pic: &CedarVideoPicture,
    width: usize,
    height: usize,
    hor_stride: usize,
    ver_stride: usize,
    uv_offset: usize,
    pts: i64,
) -> Option<ReleasedCedarPicture> {
    if !matches!(pic.e_pixel_format, PIXEL_FORMAT_NV12 | PIXEL_FORMAT_DEFAULT) {
        return None;
    }
    let fd = picture_dmabuf_fd(&handle, pic);
    if fd <= 0 {
        return None;
    }
    let needed = uv_offset.checked_add(hor_stride.checked_mul(height / 2)?)?;
    if needed == 0 {
        return None;
    }
    let size = (pic.n_buf_size.max(0) as usize).max(needed);
    let shared_fd = unsafe { libc::dup(fd) };
    if shared_fd < 0 {
        return None;
    }

    let _ = ver_stride;
    let owner = Arc::new(HeldCedarPicture {
        handle,
        picture: raw_pic,
        fd: shared_fd,
    });
    let dmabuf = Arc::new(DmaBufFrame::new(
        vec![DmaBufObject {
            fd: shared_fd,
            size,
            format_modifier: 0,
        }],
        vec![DmaBufLayer {
            format: u32::from_le_bytes(*b"NV12"),
            planes: vec![
                DmaBufPlane {
                    object_index: 0,
                    offset: 0,
                    pitch: hor_stride,
                },
                DmaBufPlane {
                    object_index: 0,
                    offset: uv_offset,
                    pitch: hor_stride,
                },
            ],
        }],
        owner,
    ));

    Some(ReleasedCedarPicture {
        backing: CedarBacking::Exported(dmabuf),
        width,
        height,
        pts,
    })
}

fn copy_picture_planes(
    pic: &CedarVideoPicture,
    width: usize,
    height: usize,
    hor_stride: usize,
    ver_stride: usize,
    uv_offset: usize,
    pts: i64,
) -> Option<ReleasedCedarPicture> {
    if pic.p_data0.is_null() || hor_stride < width || ver_stride < height {
        return None;
    }
    let y_bytes = hor_stride.checked_mul(height)?;
    let uv_rows = height / 2;
    let uv_bytes = hor_stride.checked_mul(uv_rows)?;
    let mut y_plane = vec![0_u8; y_bytes];
    unsafe {
        std::ptr::copy_nonoverlapping(pic.p_data0, y_plane.as_mut_ptr(), y_bytes);
    }

    let mut uv_plane = vec![0_u8; uv_bytes];
    match pic.e_pixel_format {
        PIXEL_FORMAT_NV12 | PIXEL_FORMAT_DEFAULT | PIXEL_FORMAT_NV21 => {
            let uv_ptr = if !pic.p_data1.is_null() {
                pic.p_data1
            } else {
                unsafe { pic.p_data0.add(uv_offset) }
            };
            unsafe {
                std::ptr::copy_nonoverlapping(uv_ptr, uv_plane.as_mut_ptr(), uv_bytes);
            }
            if pic.e_pixel_format == PIXEL_FORMAT_NV21 {
                for pair in uv_plane.chunks_exact_mut(2) {
                    pair.swap(0, 1);
                }
            }
        }
        PIXEL_FORMAT_YUV_PLANER_420 | PIXEL_FORMAT_YV12 => {
            if pic.p_data1.is_null() || pic.p_data2.is_null() {
                return None;
            }
            let chroma_stride = hor_stride / 2;
            let (u_ptr, v_ptr) = if pic.e_pixel_format == PIXEL_FORMAT_YV12 {
                (pic.p_data2, pic.p_data1)
            } else {
                (pic.p_data1, pic.p_data2)
            };
            for row in 0..uv_rows {
                let u_row = unsafe { std::slice::from_raw_parts(u_ptr.add(row * chroma_stride), width / 2) };
                let v_row = unsafe { std::slice::from_raw_parts(v_ptr.add(row * chroma_stride), width / 2) };
                let dst_row = &mut uv_plane[row * hor_stride..row * hor_stride + width];
                for col in 0..(width / 2) {
                    dst_row[col * 2] = u_row[col];
                    dst_row[col * 2 + 1] = v_row[col];
                }
            }
        }
        _ => return None,
    }

    Some(ReleasedCedarPicture {
        backing: CedarBacking::Copied(vec![
            FramePlane {
                data: Arc::from(y_plane),
                stride: hor_stride,
                rows: height,
            },
            FramePlane {
                data: Arc::from(uv_plane),
                stride: hor_stride,
                rows: uv_rows,
            },
        ]),
        width,
        height,
        pts,
    })
}
