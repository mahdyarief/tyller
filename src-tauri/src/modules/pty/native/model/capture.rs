use super::*;
use serde::Serialize;

const MAX_FRAME: usize = 12 * 1024 * 1024;
const SEARCH_STEP: Duration = Duration::from_millis(16);
const DEC_MODES: &[u16] = &[
    1, 3, 5, 6, 7, 9, 12, 25, 45, 47, 66, 69, 80, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1015,
    1016, 1047, 1048, 1049, 2004, 2026, 2031,
];
const ANSI_MODES: &[u16] = &[2, 4, 12, 20];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MetadataTrailer<'a> {
    #[serde(flatten)]
    state: &'a Value,
    event_start: u64,
    events: Vec<&'a Value>,
}

impl NativeModel {
    pub fn capture(&mut self, output: &OutputQueue, refresh: bool) -> Result<(), String> {
        self.capture_at(output, refresh, Instant::now())
    }

    pub(super) fn capture_at(
        &mut self,
        output: &OutputQueue,
        refresh: bool,
        now: Instant,
    ) -> Result<(), String> {
        let Some(ticket) = output.begin_native_capture(refresh, now) else {
            return Ok(());
        };
        if let Some(until) = self.held_until.filter(|until| *until > now) {
            output.defer_native(until);
            return Ok(());
        }
        self.retire_events(output);
        if self.overflow != 0 && self.events.len() < MAX_EVENTS {
            let dropped = std::mem::take(&mut self.overflow);
            self.events
                .push_back((0, json!({"type":"overflow","dropped":dropped})));
        }
        let (metadata, search_pending) = self.metadata()?;
        let render = &mut self.render;
        if ticket.full {
            render.request_full_refresh();
        }
        let frame = render.capture(&mut self.terminal).map_err(error)?;
        let cursor = frame.cursor;
        let has_new_events = self.events.len() > self.event_delivery.map_or(0, |(_, count)| count);
        let metadata_changed = ticket.full
            || has_new_events
            || self
                .presented
                .as_ref()
                .is_none_or(|(_, previous)| *previous != metadata);
        let render_changed = frame.full_damage
            || !frame.images.is_empty()
            || !frame.damaged_rows.is_empty()
            || frame.glyph_start != frame.glyphs.len()
            || frame.links_reset
            || frame.link_start != frame.links.len()
            || self
                .presented
                .as_ref()
                .is_none_or(|(previous, _)| *previous != cursor);
        let mut bytes = Vec::new();
        if render_changed || metadata_changed {
            bytes = output.take_native_buffer(&ticket);
            frame.encode(&mut bytes).map_err(error)?;
            let end_of_frame = bytes.len();
            if metadata_changed {
                let length_offset = bytes.len();
                bytes.extend_from_slice(&[0; 4]);
                let trailer = MetadataTrailer {
                    state: &metadata,
                    event_start: self.event_start,
                    events: self.events.iter().map(|(_, value)| value).collect(),
                };
                serde_json::to_writer(&mut bytes, &trailer).map_err(error)?;
                let metadata_len = u32::try_from(bytes.len() - length_offset - 4)
                    .map_err(|_| "Native terminal frame exceeds the wire limit")?;
                bytes[length_offset..length_offset + 4]
                    .copy_from_slice(&metadata_len.to_le_bytes());
            }
            if bytes.len() > MAX_FRAME && frame.images.len() > 4 {
                // Keep rows and metadata even if the optional bitmaps do not
                // fit. Replace the entire section with a zero placement count.
                let start = end_of_frame - frame.images.len() - 4;
                bytes[start..start + 4].copy_from_slice(&4u32.to_le_bytes());
                bytes[start + 4..start + 8].fill(0);
                bytes.drain(start + 8..end_of_frame);
            }
            if bytes.len() > MAX_FRAME {
                return Err("Native terminal frame exceeds the wire limit".into());
            }
            let frame_len = bytes.len() as u32;
            bytes[..4].copy_from_slice(&frame_len.to_le_bytes());
        }
        if let Some(end) = output.commit_native(ticket, bytes, now) {
            self.presented = Some((cursor, metadata));
            if metadata_changed && !self.events.is_empty() {
                self.event_delivery = Some((end, self.events.len()));
            }
            if search_pending {
                output.dirty_native(now + SEARCH_STEP);
            }
        } else {
            render.request_full_refresh();
        }
        Ok(())
    }

    pub(super) fn metadata(&mut self) -> Result<(Value, bool), String> {
        let mut search_matches = Vec::new();
        let mut search_pending = false;
        if let Some(search) = &mut self.search {
            search_pending = !search.step(self.search_changed).map_err(error)?;
        }
        self.search_changed = false;
        let (offset, history) = self.terminal.scroll_position().map_err(error)?;
        let origin = history.saturating_sub(offset) as u32;
        let (cursor_column, cursor_row) = self.terminal.cursor_position().map_err(error)?;
        let mut modes = DEC_MODES
            .iter()
            .copied()
            .filter(|&mode| self.terminal.mode(mode, false).unwrap_or(false))
            .collect::<Vec<_>>();
        if self.terminal.alternate_screen().map_err(error)?
            && ![47, 1047, 1049].iter().any(|mode| modes.contains(mode))
        {
            modes.push(1049);
        }
        let ansi_modes: Vec<_> = ANSI_MODES
            .iter()
            .copied()
            .filter(|&mode| self.terminal.mode(mode, true).unwrap_or(false))
            .collect();
        let markers: Vec<_> = self
            .terminal
            .marker_positions()
            .into_iter()
            .map(|(id, cell)| json!({"id":id,"line":cell.row,"column":cell.col}))
            .collect();
        let search = if let Some(search) = &self.search {
            'matches: for hit in search.viewport_matches(&self.terminal).map_err(error)? {
                let start = hit.start.row.max(origin);
                let end = hit.end.row.min(origin + u32::from(self.size.1) - 1);
                for line in start..=end {
                    if search_matches.len() == 8192 {
                        break 'matches;
                    }
                    let first = if line == hit.start.row {
                        hit.start.col
                    } else {
                        0
                    };
                    let last = if line == hit.end.row {
                        hit.end.col
                    } else {
                        self.size.0 - 1
                    };
                    search_matches.push(json!({
                        "row":line-origin,"startColumn":first,"endColumn":u32::from(last)+1,"selected":hit.selected
                    }));
                }
            }
            let (total, selected) = search.counts().map_err(error)?;
            json!({"active":true,"pending":search_pending,"complete":!search_pending,
                "generation":self.search_generation,"totalMatches":total,
                "selectedIndex":selected.map_or(-1, |index| index as i64)})
        } else {
            json!({"active":false,"pending":false,"complete":true,"generation":self.search_generation,
                "totalMatches":0,"selectedIndex":-1})
        };
        let selection =
            self.terminal
                .current_selection()
                .map_err(error)?
                .map(|(start, end, rectangle)| {
                    json!({"anchor":{"line":start.row,"column":start.col},
                "focus":{"line":end.row,"column":end.col},"rectangular":rectangle})
                });
        Ok((
            json!({
                "modes":modes,"ansiModes":ansi_modes,"kittyFlags":self.terminal.kitty_flags().map_err(error)?,
                "history":history,"offset":offset,"origin":origin,"cursorLine":history+usize::from(cursor_row),
                "cursorColumn":cursor_column,"markers":markers,
                "search":search,"searchMatches":search_matches,
                "selection":selection,"selectionSeq":self.selection_seq,
            }),
            search_pending,
        ))
    }
}
