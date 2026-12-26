//! Writes the damaged rows as records.

use std::mem::{size_of, zeroed};
use std::sync::Arc;

use tyller_vt_sys::*;

use super::cells::CellInfo;
use super::{
    ATTR_SHIFT, DECORATIONS, KITTY_PLACEHOLDER, MAX_CLUSTER, RenderBridge, RenderError,
    RowMetadata, check, out, rgba,
};

impl RenderBridge {
    pub(super) fn write_rows(
        &mut self,
        terminal: GhosttyTerminal,
        colors: &GhosttyRenderStateColors,
        rewrite_all: bool,
        invalidate_all: bool,
        allow_overflow: bool,
    ) -> Result<bool, RenderError> {
        self.damaged_rows.clear();
        let mut iter = self.native.row;
        let cells = self.native.cells;
        let fg = rgba(colors.foreground, 255);
        let blank = [0, fg, rgba(colors.background, 255), fg];
        let default = ResolvedStyle {
            words: blank,
            glyph_style: 0,
            invisible: false,
        };
        let mut sequence = [0u32; MAX_CLUSTER];
        // Iterators and views borrow the current snapshot. This block never updates it,
        // and every output points to the C type prescribed by its query key.
        unsafe {
            check(ghostty_render_state_get(
                self.native.state,
                GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                out(&mut iter),
            ))?;
            let mut next_y = 0u16;
            while if rewrite_all {
                ghostty_render_state_row_iterator_next(iter)
            } else {
                ghostty_render_state_row_iterator_next_dirty(iter, &mut next_y)
            } {
                let y = next_y;
                if rewrite_all {
                    next_y += 1;
                }
                let mut raw_row = 0u64;
                let mut raw_cells: GhosttyCellsView = zeroed();
                for (key, value) in [
                    (GHOSTTY_RENDER_STATE_ROW_DATA_RAW, out(&mut raw_row)),
                    (GHOSTTY_RENDER_STATE_ROW_DATA_CELLS_RAW, out(&mut raw_cells)),
                ] {
                    check(ghostty_render_state_row_get(iter, key, value))?;
                }
                if y >= self.rows || raw_cells.len != usize::from(self.cols) {
                    return Err(RenderError(GHOSTTY_INVALID_VALUE));
                }
                if raw_cells.ptr.is_null() {
                    return Err(RenderError(GHOSTTY_INVALID_VALUE));
                }
                let raw_cells = std::slice::from_raw_parts(raw_cells.ptr, raw_cells.len);
                let row = y as usize;
                let mut wrapped = false;
                check(ghostty_row_get(
                    raw_row,
                    GHOSTTY_ROW_DATA_WRAP_CONTINUATION,
                    out(&mut wrapped),
                ))?;
                let mut selection = GhosttyRenderStateRowSelection {
                    size: size_of::<GhosttyRenderStateRowSelection>(),
                    start_x: 0,
                    end_x: 0,
                };
                let selection = match ghostty_render_state_row_get(
                    iter,
                    GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION,
                    out(&mut selection),
                ) {
                    GHOSTTY_SUCCESS => Some((selection.start_x, selection.end_x)),
                    GHOSTTY_NO_VALUE => None,
                    error => return Err(RenderError(error)),
                };
                // A spacer head paints like an empty cell but extends a linear
                // selection to the wide character on the following row.
                let mut metadata = RowMetadata {
                    wrapped,
                    spacer_head: raw_cells.last().is_some_and(|&raw| {
                        self.cell_layout.decode(raw).wide == GHOSTTY_CELL_WIDE_SPACER_HEAD
                    }),
                    spaces: None,
                    selection,
                };
                let mut damaged = invalidate_all;

                let mut cells = cells;
                check(ghostty_render_state_row_get(
                    iter,
                    GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                    out(&mut cells),
                ))?;
                let mut row_blink = 0u16;
                let mut lead: Option<[u32; 4]> = None;
                let mut style_cache = (0u16, default);

                for (col, &raw) in raw_cells.iter().enumerate() {
                    let cell = row * raw_cells.len() + col;
                    if raw == 0 {
                        damaged |= self.records[cell] != blank || self.link_ids[cell] != 0;
                        self.records[cell] = blank;
                        self.link_ids[cell] = 0;
                        lead = None;
                        continue;
                    }
                    let info = self.cell_layout.decode(raw);
                    let mut words = blank;
                    if info.wide != GHOSTTY_CELL_WIDE_SPACER_HEAD {
                        let style = if info.bg_only() || info.style_id != style_cache.0 {
                            let style = resolve_style(cells, col as u16, &info, colors)?;
                            if !info.bg_only() {
                                style_cache = (info.style_id, style);
                            }
                            style
                        } else {
                            style_cache.1
                        };
                        words = style.words;
                        if info.wide == GHOSTTY_CELL_WIDE_SPACER_TAIL {
                            words = lead.unwrap_or(words);
                            words[0] &= DECORATIONS << ATTR_SHIFT;
                        } else {
                            if info.wide == GHOSTTY_CELL_WIDE_WIDE {
                                words[0] |= 1 << (ATTR_SHIFT + 6);
                            }
                            if info.codepoint == 32 && !style.invisible {
                                let x = col as u16;
                                metadata.spaces.get_or_insert((x, x)).1 = x + 1;
                            } else if info.codepoint > 32
                                && info.codepoint != KITTY_PLACEHOLDER
                                && !style.invisible
                            {
                                let count =
                                    if info.content == GHOSTTY_CELL_CONTENT_CODEPOINT_GRAPHEME {
                                        read_cluster(cells, col as u16, &mut sequence)?
                                    } else {
                                        sequence[0] = info.codepoint;
                                        1
                                    };
                                if count != 0 {
                                    match self.glyphs.intern(&sequence[..count], style.glyph_style)
                                    {
                                        Some(id) => {
                                            words[0] |= id;
                                            row_blink +=
                                                u16::from(words[0] & (1 << (ATTR_SHIFT + 5)) != 0);
                                        }
                                        None if !allow_overflow => return Ok(false),
                                        None => {}
                                    }
                                }
                            }
                        }
                    }
                    lead = (info.wide == GHOSTTY_CELL_WIDE_WIDE).then_some(words);
                    let link = if info.hyperlink {
                        self.link_for_cell(terminal, col as u16, y as u32)?
                    } else {
                        0
                    };
                    damaged |= self.records[cell] != words || self.link_ids[cell] != link;
                    self.records[cell] = words;
                    self.link_ids[cell] = link;
                }
                damaged |= self.row_metadata[row] != metadata;
                self.row_metadata[row] = metadata;
                self.blinking_cells =
                    self.blinking_cells - u32::from(self.row_blink[row]) + u32::from(row_blink);
                self.row_blink[row] = row_blink;
                if damaged {
                    self.damaged_rows.push(row as u16);
                }
            }
        }
        Ok(true)
    }

    fn link_for_cell(
        &mut self,
        terminal: GhosttyTerminal,
        x: u16,
        y: u32,
    ) -> Result<u32, RenderError> {
        let point = GhosttyPoint {
            tag: GHOSTTY_POINT_TAG_VIEWPORT,
            value: GhosttyPointValue {
                coordinate: GhosttyPointCoordinate { x, y },
            },
        };
        // The viewport coordinate comes from the current snapshot of this terminal.
        // The grid ref is used before any operation that could invalidate it.
        let mut grid: GhosttyGridRef = unsafe { zeroed() };
        let mut len = 0;
        unsafe {
            check(ghostty_terminal_grid_ref(terminal, point, &mut grid))?;
            let mut result = ghostty_grid_ref_hyperlink_uri(
                &grid,
                self.link_scratch.as_mut_ptr(),
                self.link_scratch.len(),
                &mut len,
            );
            if result == GHOSTTY_OUT_OF_SPACE {
                self.link_scratch.resize(len, 0);
                result = ghostty_grid_ref_hyperlink_uri(
                    &grid,
                    self.link_scratch.as_mut_ptr(),
                    self.link_scratch.len(),
                    &mut len,
                );
            }
            if result == GHOSTTY_NO_VALUE {
                return Ok(0);
            }
            check(result)?;
        }
        if len == 0 {
            return Ok(0);
        }
        let uri = &self.link_scratch[..len];
        if let Some(&id) = self.link_map.get(uri) {
            return Ok(id);
        }
        let uri: Arc<[u8]> = uri.into();
        let id = self.links.len() as u32 + 1;
        self.link_bytes += uri.len();
        self.link_map.insert(Arc::clone(&uri), id);
        self.links.push(uri);
        Ok(id)
    }
}

#[derive(Clone, Copy)]
struct ResolvedStyle {
    words: [u32; 4],
    glyph_style: usize,
    invisible: bool,
}

unsafe fn resolve_style(
    cells: GhosttyRenderStateRowCells,
    col: u16,
    info: &CellInfo,
    colors: &GhosttyRenderStateColors,
) -> Result<ResolvedStyle, RenderError> {
    let mut style: GhosttyStyle = unsafe { zeroed() };
    let mut bg = colors.background;
    // The column is in range of the current iterator row. All outputs use the documented C types.
    unsafe {
        check(ghostty_render_state_row_cells_select(cells, col))?;
        if info.style_id != 0 {
            check(ghostty_render_state_row_cells_get(
                cells,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                out(&mut style),
            ))?;
        }
        if info.bg_only() {
            match ghostty_render_state_row_cells_get(
                cells,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR,
                out(&mut bg),
            ) {
                GHOSTTY_SUCCESS | GHOSTTY_NO_VALUE => {}
                error => return Err(RenderError(error)),
            }
        } else {
            bg = style_color(style.bg_color, &colors.palette).unwrap_or(bg);
        }
    }
    let fg = style_color(style.fg_color, &colors.palette).unwrap_or(colors.foreground);
    let flags = style.flags;
    let attrs = u32::from((flags >> GHOSTTY_STYLE_UNDERLINE_SHIFT) & 7)
        | (u32::from((flags & 0x40) != 0) << 3)
        | (u32::from((flags & 0x80) != 0) << 4)
        | (u32::from((flags & 0x08) != 0) << 5);
    let (fg, bg) = if flags & 0x10 != 0 {
        (bg, fg)
    } else {
        (fg, bg)
    };
    let ul = style_color(style.underline_color, &colors.palette).unwrap_or(fg);
    Ok(ResolvedStyle {
        words: [
            attrs << ATTR_SHIFT,
            rgba(fg, if flags & 4 != 0 { 128 } else { 255 }),
            rgba(bg, 255),
            rgba(ul, 255),
        ],
        glyph_style: usize::from(flags & 3),
        invisible: flags & 0x20 != 0,
    })
}

fn style_color(
    color: GhosttyStyleColor,
    palette: &[GhosttyColorRgb; 256],
) -> Option<GhosttyColorRgb> {
    // The tag chooses the initialized member of the color union.
    unsafe {
        match color.tag as GhosttyStyleColorTag {
            GHOSTTY_STYLE_COLOR_PALETTE => Some(palette[usize::from(color.value.palette)]),
            GHOSTTY_STYLE_COLOR_RGB => Some(color.value.rgb),
            _ => None,
        }
    }
}

unsafe fn read_cluster(
    cells: GhosttyRenderStateRowCells,
    col: u16,
    sequence: &mut [u32; MAX_CLUSTER],
) -> Result<usize, RenderError> {
    let mut buffer = GhosttyCodepointBuffer {
        ptr: sequence.as_mut_ptr(),
        cap: sequence.len(),
        len: 0,
    };
    // The iterator is positioned on a valid row. The buffer describes a live writable slice.
    unsafe {
        check(ghostty_render_state_row_cells_select(cells, col))?;
        match ghostty_render_state_row_cells_get(
            cells,
            GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
            out(&mut buffer),
        ) {
            GHOSTTY_SUCCESS => Ok(buffer.len),
            GHOSTTY_OUT_OF_SPACE => Ok(0),
            error => Err(RenderError(error)),
        }
    }
}
