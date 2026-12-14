//! Raw bindings to the vendored libdeflate, including `libdeflate_deflate_compress_chunk`,
//! the addition that lets one DEFLATE stream be compressed in independent chunks.

use std::ffi::{c_int, c_void};

/// An opaque libdeflate compressor.
#[repr(C)]
pub struct Compressor {
    _private: [u8; 0],
}

/// An opaque libdeflate decompressor.
#[repr(C)]
pub struct Decompressor {
    _private: [u8; 0],
}

unsafe extern "C" {
    pub fn libdeflate_alloc_compressor(level: c_int) -> *mut Compressor;
    pub fn libdeflate_free_compressor(compressor: *mut Compressor);
    pub fn libdeflate_deflate_compress_bound(compressor: *mut Compressor, in_nbytes: usize) -> usize;
    pub fn libdeflate_deflate_compress_chunk(
        compressor: *mut Compressor,
        input: *const c_void,
        in_nbytes: usize,
        out: *mut c_void,
        out_nbytes_avail: usize,
        is_last: c_int,
    ) -> usize;
    pub fn libdeflate_alloc_decompressor() -> *mut Decompressor;
    pub fn libdeflate_free_decompressor(decompressor: *mut Decompressor);
    pub fn libdeflate_deflate_decompress_ex(
        decompressor: *mut Decompressor,
        input: *const c_void,
        in_nbytes: usize,
        out: *mut c_void,
        out_nbytes_avail: usize,
        actual_in_nbytes_ret: *mut usize,
        actual_out_nbytes_ret: *mut usize,
    ) -> c_int;
    pub fn libdeflate_crc32(crc: u32, buffer: *const c_void, len: usize) -> u32;
}
