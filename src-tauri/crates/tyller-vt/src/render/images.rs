use super::*;

const MAX_PLACEMENTS: usize = 256;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Images {
    generation: Option<u64>,
    visible: bool,
}

impl Images {
    // TVT flag 4 carries a complete replacement, including zero placements
    // for delete. Unchanged frames borrow nothing from the last packet.
    pub(super) fn capture(
        &mut self,
        native: &mut NativeRender,
        terminal: GhosttyTerminal,
        full: bool,
    ) -> Result<Vec<u8>, RenderError> {
        let mut generation = 0u64;
        // The state has just been updated. Neither the terminal nor the
        // state is mutated while reading borrowed placement / pixel data.
        unsafe {
            check(ghostty_render_state_get(
                native.state,
                GHOSTTY_RENDER_STATE_DATA_IMAGE_PLACEMENTS_GENERATION,
                out(&mut generation),
            ))?;
            if !full && self.generation == Some(generation) {
                return Ok(Vec::new());
            }
            check(ghostty_render_state_get(
                native.state,
                GHOSTTY_RENDER_STATE_DATA_IMAGE_ITERATOR,
                out(&mut native.images),
            ))?;
        }
        let mut storage: GhosttyKittyGraphics = null_mut();
        let mut records = Vec::new();
        let mut pixels = Vec::new();
        let mut offsets = HashMap::new();
        for _ in 0..MAX_PLACEMENTS {
            if !unsafe { ghostty_render_state_image_iterator_next(native.images) } {
                break;
            }
            if storage.is_null() {
                unsafe {
                    check(ghostty_terminal_get(
                        terminal,
                        GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                        out(&mut storage),
                    ))?;
                }
            }
            let mut words = placement(native.images)?;
            let id = words[0];
            let info = match offsets.get(&id) {
                Some(info) => *info,
                None => {
                    let Some(info) = copy_pixels(storage, id, &mut pixels) else {
                        continue;
                    };
                    offsets.insert(id, info);
                    info
                }
            };
            words[1..6].copy_from_slice(&info);
            records.push(words);
        }
        self.generation = Some(generation);
        let previous = self.visible;
        self.visible = !records.is_empty();
        if !previous && !self.visible {
            return Ok(Vec::new());
        }
        // Same little-endian structure as KittyPlacementAbi in tyller.zig,
        // with pixel offsets relative to the count instead of WASM pointers.
        let start = 4 + records.len() * 76;
        let mut bytes = Vec::with_capacity(start + pixels.len());
        bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for mut record in records {
            record[4] += start as u32;
            for word in record {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        bytes.extend(pixels);
        Ok(bytes)
    }
}

fn placement(it: GhosttyRenderStateImageIterator) -> Result<[u32; 19], RenderError> {
    let mut words = [0u32; 19];
    for (slot, key) in [
        (0, GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_ID),
        (6, GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_COL),
        (7, GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_ROW),
        (8, GHOSTTY_RENDER_STATE_IMAGE_DATA_Z),
        (9, GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_WIDTH),
        (10, GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_HEIGHT),
        (11, GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_X),
        (12, GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_Y),
        (13, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_X),
        (14, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_Y),
        (15, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_WIDTH),
        (16, GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_HEIGHT),
        (17, GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_PLACEMENT_ID),
    ] {
        // Each key returns a 32-bit word, including signed coordinates.
        unsafe {
            check(ghostty_render_state_image_get(
                it,
                key,
                out(&mut words[slot]),
            ))?;
        }
    }
    words[18] = u32::from(words[17] != 0);
    Ok(words)
}

fn copy_pixels(storage: GhosttyKittyGraphics, id: u32, dst: &mut Vec<u8>) -> Option<[u32; 5]> {
    let (mut width, mut height, mut format) = (0u32, 0u32, 0u32);
    let mut data = GhosttyString {
        ptr: null(),
        len: 0,
    };
    // These fields are valid until the next terminal mutation. Pending
    // images may have no pixels yet and must not reach the renderer.
    unsafe {
        let image = ghostty_kitty_graphics_image(storage, id);
        if image.is_null() {
            return None;
        }
        for (key, value) in [
            (GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH, out(&mut width)),
            (GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT, out(&mut height)),
            (GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_FORMAT, out(&mut format)),
            (GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_PIXELS, out(&mut data)),
        ] {
            check(ghostty_kitty_graphics_image_get(image, key, value)).ok()?;
        }
    }
    let channels = match format {
        GHOSTTY_KITTY_IMAGE_FORMAT_RGB => 3,
        GHOSTTY_KITTY_IMAGE_FORMAT_RGBA => 4,
        _ => return None,
    };
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || data.ptr.is_null()
        || data.len > MAX_BYTES - dst.len()
        || data.len != (width * height * channels) as usize
    {
        return None;
    }
    let offset = dst.len() as u32;
    dst.extend_from_slice(unsafe { std::slice::from_raw_parts(data.ptr, data.len) });
    Some([channels, width, height, offset, data.len as u32])
}
