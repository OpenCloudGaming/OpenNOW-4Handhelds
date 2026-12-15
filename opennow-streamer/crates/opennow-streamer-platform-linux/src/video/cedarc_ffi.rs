#![allow(non_camel_case_types, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_void};

// EVIDEOCODECFORMAT from Allwinner libcedarc vbasetype.h
pub const VIDEO_CODEC_FORMAT_H264: i32 = 0x115;
pub const VIDEO_CODEC_FORMAT_H265: i32 = 0x116;

// EPIXELFORMAT from Allwinner libcedarc vbasetype.h
pub const PIXEL_FORMAT_DEFAULT: i32 = 0;
pub const PIXEL_FORMAT_YUV_PLANER_420: i32 = 1;
pub const PIXEL_FORMAT_YV12: i32 = 4;
pub const PIXEL_FORMAT_NV21: i32 = 5;
pub const PIXEL_FORMAT_NV12: i32 = 6;
pub const PIXEL_FORMAT_YUV_MB32_420: i32 = 7;

// EVDECODERESULT from Allwinner libcedarc vdecoder.h
pub const VDECODE_RESULT_UNSUPPORTED: i32 = -1;
pub const VDECODE_RESULT_OK: i32 = 0;
pub const VDECODE_RESULT_FRAME_DECODED: i32 = 1;
pub const VDECODE_RESULT_CONTINUE: i32 = 2;
pub const VDECODE_RESULT_KEYFRAME_DECODED: i32 = 3;
pub const VDECODE_RESULT_NO_FRAME_BUFFER: i32 = 4;
pub const VDECODE_RESULT_NO_BITSTREAM: i32 = 5;
pub const VDECODE_RESULT_RESOLUTION_CHANGE: i32 = 6;

pub type CedarVideoDecoder = c_void;

#[repr(C)]
pub struct ScMemOpsS {
    pub open: Option<unsafe extern "C" fn() -> i32>,
    pub open2: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32>,
    pub close: Option<unsafe extern "C" fn()>,
    pub total_size: Option<unsafe extern "C" fn() -> i32>,
    pub palloc: Option<unsafe extern "C" fn(i32, *mut c_void, *mut c_void) -> *mut c_void>,
    pub palloc_no_cache:
        Option<unsafe extern "C" fn(i32, *mut c_void, *mut c_void) -> *mut c_void>,
    pub pfree: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void)>,
    pub flush_cache: Option<unsafe extern "C" fn(*mut c_void, i32)>,
    pub ve_get_phyaddr: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub ve_get_viraddr: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub cpu_get_phyaddr: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub cpu_get_viraddr: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub mem_set: Option<unsafe extern "C" fn(*mut c_void, i32, usize) -> i32>,
    pub mem_cpy: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> i32>,
    pub mem_read: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> i32>,
    pub mem_write: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> i32>,
    pub setup: Option<unsafe extern "C" fn() -> i32>,
    pub shutdown: Option<unsafe extern "C" fn() -> i32>,
    pub get_ve_addr_offset: Option<unsafe extern "C" fn() -> u32>,
    pub get_debug_info: Option<unsafe extern "C" fn(*mut c_char, i32) -> i32>,
    pub get_vir_by_fd: Option<unsafe extern "C" fn(i32) -> *mut c_void>,
    pub get_phy_by_fd: Option<unsafe extern "C" fn(i32, *mut c_void) -> i32>,
    pub free_phy_by_fd: Option<unsafe extern "C" fn(i32, usize) -> i32>,
    pub get_fd_by_vir: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CedarVideoStreamInfo {
    pub e_codec_format: i32,
    pub n_width: i32,
    pub n_height: i32,
    pub n_frame_rate: i32,
    pub n_frame_duration: i32,
    pub n_aspect_ratio: i32,
    pub b_is_3d_stream: i32,
    pub n_codec_specific_data_len: i32,
    pub p_codec_specific_data: *mut c_char,
    pub b_secure_stream_flag: i32,
    pub b_secure_stream_flag_level1: i32,
    pub b_is_frame_package: i32,
    pub h265_reference_picture_num: i32,
    pub b_re_open_engine: i32,
    pub b_is_frame_cts_test_flag: i32,
    pub _reserved: [u8; 32],
}

impl Default for CedarVideoStreamInfo {
    fn default() -> Self {
        // SAFETY: All-zero representation is valid for this POD C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CedarVConfig {
    pub b_scale_down_en: i32,
    pub b_rotation_en: i32,
    pub b_sec_output_en: i32,
    pub n_horizon_scale_down_ratio: i32,
    pub n_vertical_scale_down_ratio: i32,
    pub n_sd_width: i32,
    pub n_sd_height: i32,
    pub b_any_size_sd: i32,
    pub n_sec_horizon_scale_down_ratio: i32,
    pub n_sec_vertical_scale_down_ratio: i32,
    pub n_rotate_degree: i32,
    pub b_thumbnail_mode: i32,
    pub e_output_pixel_format: i32,
    pub e_sec_output_pixel_format: i32,
    pub b_no_b_frames: i32,
    pub b_disable_3d: i32,
    pub b_support_maf: i32,
    pub b_disp_error_frame: i32,
    pub n_vbv_buffer_size: i32,
    pub n_frame_buffer_num: i32,
    pub b_secureos_en: i32,
    pub b_gpu_buf_valid: i32,
    pub n_align_stride: i32,
    pub b_is_soft_decoder_flag: i32,
    pub b_vir_malloc_sbm: i32,
    pub b_support_palloc_buf_before_decode: i32,
    pub n_de_interlace_holding_frame_buffer_num: i32,
    pub n_display_holding_frame_buffer_num: i32,
    pub n_rotate_holding_frame_buffer_num: i32,
    pub n_decode_smooth_frame_buffer_num: i32,
    pub b_is_tv_stream: i32,
    pub b_adapte_drop_frame: i32,
    pub memops: *mut ScMemOpsS,
    pub e_ctl_afbc_mode: i32,
    pub e_ctl_iptv_mode: i32,
    pub ve_ops_s: *mut c_void,
    pub p_ve_ops_self: *mut c_void,
    pub b_convert_vp9_10bit_to_8bit: i32,
    pub n_ve_freq: u32,
    pub b_called_by_omx_flag: i32,
    pub b_set_proc_info_enable: i32,
    pub n_set_proc_info_freq: i32,
    pub n_channel_num: i32,
    pub n_support_max_width: i32,
    pub n_support_max_height: i32,
    pub common_config_flag: i32,
    pub b_atm_flag: i32,
    pub n_lbc_lossy_com_mod: i32,
    pub b_is_lossy: u32,
    pub b_rc_en: u32,
    pub _reserved: [u8; 64],
}

impl Default for CedarVConfig {
    fn default() -> Self {
        // SAFETY: All-zero representation is valid for this POD C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CedarVideoStreamDataInfo {
    pub p_data: *mut c_char,
    pub n_length: i32,
    pub n_pts: i64,
    pub n_pcr: i64,
    pub b_is_first_part: i32,
    pub b_is_last_part: i32,
    pub n_id: i32,
    pub n_stream_index: i32,
    pub b_valid: i32,
    pub b_video_info_flag: u32,
    pub p_video_info: *mut c_void,
}

impl Default for CedarVideoStreamDataInfo {
    fn default() -> Self {
        // SAFETY: All-zero representation is valid for this POD C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
pub struct CedarVideoPicture {
    pub n_id: i32,
    pub n_stream_index: i32,
    pub e_pixel_format: i32,
    pub n_width: i32,
    pub n_height: i32,
    pub n_line_stride: i32,
    pub n_top_offset: i32,
    pub n_left_offset: i32,
    pub n_bottom_offset: i32,
    pub n_right_offset: i32,
    pub n_frame_rate: i32,
    pub n_aspect_ratio: i32,
    pub b_is_progressive: i32,
    pub b_top_field_first: i32,
    pub b_repeat_top_field: i32,
    pub n_pts: i64,
    pub n_pcr: i64,
    pub p_data0: *mut u8,
    pub p_data1: *mut u8,
    pub p_data2: *mut u8,
    pub p_data3: *mut u8,
    pub b_maf_valid: i32,
    pub p_maf_data: *mut u8,
    pub n_maf_flag_stride: i32,
    pub b_pre_frm_valid: i32,
    pub n_buf_id: i32,
    pub phy_y_buf_addr: usize,
    pub phy_c_buf_addr: usize,
    pub p_private: *mut c_void,
    pub n_buf_fd: i32,
    pub n_buf_status: i32,
    pub b_top_field_error: i32,
    pub b_bottom_field_error: i32,
    pub n_color_primary: i32,
    pub b_frame_error_flag: i32,
    pub p_meta_data: *mut c_void,
    pub video_full_range_flag: i32,
    pub transfer_characteristics: i32,
    pub matrix_coeffs: i32,
    pub colour_primaries: u8,
    pub n_lower2bit_buf_size: i32,
    pub n_lower2bit_buf_offset: i32,
    pub n_lower2bit_buf_stride: i32,
    pub b_10bit_pic_flag: i32,
    pub b_enable_afbc_flag: i32,
    pub n_buf_size: i32,
    pub n_afbc_size: i32,
    pub n_debug_count: i32,
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use std::mem::offset_of;

    use super::*;

    #[test]
    fn cedarc_sun55iw3_abi_offsets_match_64bit_headers() {
        assert_eq!(offset_of!(CedarVConfig, e_output_pixel_format), 0x30);
        assert_eq!(offset_of!(CedarVConfig, memops), 0x80);
        assert_eq!(offset_of!(CedarVideoPicture, p_data0), 0x50);
        assert_eq!(offset_of!(CedarVideoPicture, p_data1), 0x58);
        assert_eq!(offset_of!(CedarVideoPicture, n_buf_fd), 0xa8);
    }
}
