mod cells;
mod images;
pub(crate) use images::append_replay_images;
mod rows;

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::Arc;

use tyller_vt_sys::*;

use crate::{Terminal, frame::RenderFrame};

use cells::CellLayout;

const MAX_GLYPHS: usize = 16 * 1024;
const MAX_GLYPH_WORDS: usize = 256 * 1024;
const MAX_CLUSTER: usize = 1024;
const KITTY_PLACEHOLDER: u32 = 0x10eeee;
const ATTR_SHIFT: u32 = 24;
const DECORATIONS: u32 = 0x1f;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
    pub visible: bool,
    pub style: u8,
    pub blinking: bool,
    pub wide_tail: bool,
    pub color_rgba: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowMetadata {
    pub wrapped: bool,
    /// The last cell is padding before a wide glyph on the next row.
    pub spacer_head: bool,
    /// Half-open extent of explicit ASCII spaces for cached linear copies.
    /// Only prefixes, suffixes and full rows can affect row breaks.
    pub spaces: Option<(u16, u16)>,
    /// Inclusive columns.
    pub selection: Option<(u16, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub codepoints: Arc<[u32]>,
    pub style: u32,
}

#[derive(Debug)]
pub struct RenderError(pub GhosttyResult);

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "libghostty-vt render error ({})", self.0)
    }
}

impl std::error::Error for RenderError {}

fn check(result: GhosttyResult) -> Result<(), RenderError> {
    if result == GHOSTTY_SUCCESS {
        Ok(())
    } else {
        Err(RenderError(result))
    }
}

fn out<T>(value: &mut T) -> *mut c_void {
    (value as *mut T).cast()
}

struct NativeRender {
    images: GhosttyRenderStateImageIterator,
    state: GhosttyRenderState,
    row: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
}

impl NativeRender {
    fn new() -> Result<Self, RenderError> {
        let mut render = Self {
            images: null_mut(),
            state: null_mut(),
            row: null_mut(),
            cells: null_mut(),
        };
        // The default allocator and each output pointer are valid for the call.
        unsafe {
            check(ghostty_render_state_new(null(), &mut render.state))?;
            check(ghostty_render_state_image_iterator_new(
                null(),
                &mut render.images,
            ))?;
            check(ghostty_render_state_row_iterator_new(
                null(),
                &mut render.row,
            ))?;
            check(ghostty_render_state_row_cells_new(
                null(),
                &mut render.cells,
            ))?;
        }
        Ok(render)
    }
}

impl Drop for NativeRender {
    fn drop(&mut self) {
        // Each non-null handle was allocated by its corresponding constructor.
        unsafe {
            ghostty_render_state_image_iterator_free(self.images);
            if !self.cells.is_null() {
                ghostty_render_state_row_cells_free(self.cells);
            }
            if !self.row.is_null() {
                ghostty_render_state_row_iterator_free(self.row);
            }
            if !self.state.is_null() {
                ghostty_render_state_free(self.state);
            }
        }
    }
}

struct GlyphTable {
    entries: Vec<Glyph>,
    ascii: [[u32; 4]; 128],
    others: [HashMap<Arc<[u32]>, u32>; 4],
    words: usize,
}

impl GlyphTable {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            ascii: [[0; 4]; 128],
            others: Default::default(),
            words: 0,
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.ascii = [[0; 4]; 128];
        self.others.iter_mut().for_each(HashMap::clear);
        self.words = 0;
    }

    /// Returns None when the table must start a new epoch.
    fn intern(&mut self, codepoints: &[u32], style: usize) -> Option<u32> {
        let ascii = codepoints.len() == 1 && codepoints[0] < 128;
        let existing = if ascii {
            self.ascii[codepoints[0] as usize][style]
        } else {
            self.others[style].get(codepoints).copied().unwrap_or(0)
        };
        if existing != 0 {
            return Some(existing);
        }
        let words = 3 + codepoints.len();
        if self.entries.len() == MAX_GLYPHS || self.words + words > MAX_GLYPH_WORDS {
            return None;
        }

        let id = self.entries.len() as u32 + 1;
        let codepoints: Arc<[u32]> = codepoints.into();
        if ascii {
            self.ascii[codepoints[0] as usize][style] = id;
        } else {
            self.others[style].insert(Arc::clone(&codepoints), id);
        }
        self.entries.push(Glyph {
            codepoints,
            style: style as u32,
        });
        self.words += words;
        Some(id)
    }
}

pub struct RenderBridge {
    images: images::Images,
    native: NativeRender,
    cell_layout: &'static CellLayout,
    terminal_identity: Option<u64>,
    cols: u16,
    rows: u16,
    valid: bool,
    epoch: u32,
    glyphs: GlyphTable,
    links: Vec<Arc<[u8]>>,
    link_map: HashMap<Arc<[u8]>, u32>,
    link_bytes: usize,
    link_scratch: Vec<u8>,
    records: Vec<[u32; 4]>,
    link_ids: Vec<u32>,
    row_metadata: Vec<RowMetadata>,
    row_blink: Vec<u16>,
    blinking_cells: u32,
    damaged_rows: Vec<u16>,
}

impl RenderBridge {
    /// Create a bridge for a single terminal. Its successive captures form one delta stream.
    pub fn new() -> Result<Self, RenderError> {
        Ok(Self {
            images: images::Images::default(),
            native: NativeRender::new()?,
            cell_layout: CellLayout::linked()?,
            terminal_identity: None,
            cols: 0,
            rows: 0,
            valid: false,
            // The adapted model starts at 1 and advances once when it selects GPU format.
            epoch: 2,
            glyphs: GlyphTable::new(),
            links: Vec::new(),
            link_map: HashMap::new(),
            link_bytes: 0,
            link_scratch: Vec::new(),
            records: Vec::new(),
            link_ids: Vec::new(),
            row_metadata: Vec::new(),
            row_blink: Vec::new(),
            blinking_cells: 0,
            damaged_rows: Vec::new(),
        })
    }

    /// Capture the terminal assigned to this bridge. Consume each frame in capture order.
    pub fn capture(&mut self, terminal: &mut Terminal) -> Result<RenderFrame<'_>, RenderError> {
        let identity = terminal.render_identity();
        if *self.terminal_identity.get_or_insert(identity) != identity {
            return Err(RenderError(GHOSTTY_INVALID_VALUE));
        }
        match self.update(terminal.raw()) {
            Ok((cursor, glyph_start, link_start, links_reset, full_damage)) => Ok(RenderFrame {
                images: self
                    .images
                    .capture(&mut self.native, terminal.raw(), full_damage)?,
                rows: self.rows,
                cols: self.cols,
                epoch: self.epoch,
                cursor,
                full_damage,
                damaged_rows: &self.damaged_rows,
                records: &self.records,
                link_ids: &self.link_ids,
                row_metadata: &self.row_metadata,
                blinking_cells: self.blinking_cells,
                glyphs: &self.glyphs.entries,
                glyph_start,
                links: &self.links,
                link_start,
                links_reset,
            }),
            Err(error) => {
                self.request_full_refresh();
                Err(error)
            }
        }
    }

    /// After losing a frame, request a complete viewport and new tables on the next capture.
    pub fn request_full_refresh(&mut self) {
        self.valid = false;
        // A new bridge already starts with a full viewport and empty tables.
        if self.terminal_identity.is_some() {
            self.reset_glyphs();
        }
    }

    fn reset_glyphs(&mut self) {
        self.glyphs.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn reset_links(&mut self) {
        self.links.clear();
        self.link_map.clear();
        self.link_bytes = 0;
    }

    fn update(
        &mut self,
        terminal: GhosttyTerminal,
    ) -> Result<(Cursor, usize, usize, bool, bool), RenderError> {
        let state = self.native.state;
        let (mut rows, mut cols, mut dirty) = (0u16, 0u16, 0 as GhosttyRenderStateDirty);
        // All-zero values of the C structs are valid, including flags and color tags.
        let mut colors: GhosttyRenderStateColors = unsafe { zeroed() };
        colors.size = size_of::<GhosttyRenderStateColors>();
        let mut cursor: GhosttyRenderStateCursor = unsafe { zeroed() };
        cursor.size = size_of::<GhosttyRenderStateCursor>();

        // The state and terminal are live, and each data key is paired with its C output type.
        unsafe {
            check(ghostty_render_state_update(state, terminal))?;
            for (key, value) in [
                (GHOSTTY_RENDER_STATE_DATA_ROWS, out(&mut rows)),
                (GHOSTTY_RENDER_STATE_DATA_COLS, out(&mut cols)),
                (GHOSTTY_RENDER_STATE_DATA_DIRTY, out(&mut dirty)),
                (GHOSTTY_RENDER_STATE_DATA_COLORS, out(&mut colors)),
                (GHOSTTY_RENDER_STATE_DATA_CURSOR, out(&mut cursor)),
            ] {
                check(ghostty_render_state_get(state, key, value))?;
            }
        }

        let mut full_damage = !self.valid || (rows, cols) != (self.rows, self.cols);
        if full_damage {
            self.rows = rows;
            self.cols = cols;
            let count = usize::from(rows) * usize::from(cols);
            self.records.resize(count, [0; 4]);
            self.link_ids.resize(count, 0);
            self.row_metadata
                .resize(usize::from(rows), RowMetadata::default());
            self.row_blink.clear();
            self.row_blink.resize(usize::from(rows), 0);
            self.blinking_cells = 0;
        }
        let mut glyph_start = self.glyphs.entries.len();
        let mut links_reset = full_damage
            || dirty == GHOSTTY_RENDER_STATE_DIRTY_FULL
            || self.link_bytes > 64 * 1024
            || self.links.len() > 4 * 1024;
        let mut link_start = self.links.len();
        if links_reset {
            self.reset_links();
            link_start = 0;
        }

        let rewrite_all = full_damage || (links_reset && dirty != GHOSTTY_RENDER_STATE_DIRTY_FULL);
        if !self.write_rows(terminal, &colors, rewrite_all, full_damage, false)? {
            self.reset_glyphs();
            self.reset_links();
            glyph_start = 0;
            link_start = 0;
            full_damage = true;
            links_reset = true;
            self.write_rows(terminal, &colors, true, true, true)?;
        }
        // The snapshot is complete, so the next capture can consume only the new damage.
        check(unsafe { ghostty_render_state_clean(state) })?;
        self.valid = true;

        let cursor = Cursor {
            row: if cursor.viewport_has_value {
                cursor.viewport_y
            } else {
                0
            },
            col: if cursor.viewport_has_value {
                cursor.viewport_x
            } else {
                0
            },
            visible: cursor.viewport_has_value && cursor.visible,
            blinking: cursor.blinking,
            wide_tail: cursor.viewport_has_value && cursor.wide_tail,
            color_rgba: if colors.cursor_has_value {
                rgba(colors.cursor, 255)
            } else {
                0
            },
            style: match cursor.visual_style {
                GHOSTTY_CURSOR_STYLE_BAR => 1,
                GHOSTTY_CURSOR_STYLE_UNDERLINE => 2,
                GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => 3,
                _ => 0,
            },
        };
        Ok((cursor, glyph_start, link_start, links_reset, full_damage))
    }
}

fn rgba(rgb: GhosttyColorRgb, alpha: u8) -> u32 {
    u32::from_le_bytes([rgb.r, rgb.g, rgb.b, alpha])
}

#[cfg(test)]
#[path = "tests/render.rs"]
mod tests;
