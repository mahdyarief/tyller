use super::{Error, check, sys};
use std::{ffi::c_void, sync::OnceLock};

const LIMIT: usize = 2 * 1024 * 1024;

pub(super) fn install() -> Result<(), Error> {
    static INIT: OnceLock<Result<(), Error>> = OnceLock::new();
    // Ghostty's process-wide hook must be installed before any terminal is created.
    *INIT.get_or_init(|| unsafe {
        check(sys::ghostty_sys_set(
            sys::GHOSTTY_SYS_OPT_DECODE_PNG,
            decode as *const c_void,
        ))
    })
}

unsafe extern "C" fn decode(
    _: *mut c_void,
    allocator: *const sys::GhosttyAllocator,
    data: *const u8,
    len: usize,
    out: *mut sys::GhosttySysImage,
) -> bool {
    if len == 0 || len > LIMIT || data.is_null() || out.is_null() || allocator.is_null() {
        return false;
    }
    // The C library lends the input for this call and takes ownership of the allocated output.
    let input = unsafe { std::slice::from_raw_parts(data, len) };
    let Ok(Some((width, height, pixels))) = std::panic::catch_unwind(|| rgba(input)) else {
        return false;
    };
    unsafe {
        let ptr = sys::ghostty_alloc(allocator, pixels.len());
        if ptr.is_null() {
            return false;
        }
        ptr.copy_from_nonoverlapping(pixels.as_ptr(), pixels.len());
        out.write(sys::GhosttySysImage {
            width,
            height,
            data: ptr,
            data_len: pixels.len(),
        });
    }
    true
}

fn rgba(input: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new_with_limits(input, png::Limits { bytes: LIMIT });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let (width, height) = decoder.read_header_info().ok()?.size();
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || width * height > (LIMIT / 4) as u32
    {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let mut data = vec![0; reader.output_buffer_size()];
    let output = reader.next_frame(&mut data).ok()?;
    reader.finish().ok()?;
    if output.color_type == png::ColorType::Rgba {
        return Some((width, height, data));
    }
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for pixel in data.chunks_exact(output.color_type.samples()) {
        pixels.extend_from_slice(&match pixel {
            &[g] => [g, g, g, 255],
            &[g, a] => [g, g, g, a],
            &[r, g, b] => [r, g, b, 255],
            _ => return None,
        });
    }
    Some((width, height, pixels))
}
