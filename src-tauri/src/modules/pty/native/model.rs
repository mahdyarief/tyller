use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use tyller_vt::{render::Cursor, Cell, RenderBridge, Search, Terminal, TerminalEvent};

use super::{NativeFailure, NativeIntent, SearchDirection};
use crate::modules::pty::{queue::OutputQueue, terminal_colors::TerminalColors};

const DEFAULT_SCROLLBACK: usize = 10_000;
const MAX_CELLS: usize = 256 * 1024;
const MAX_EVENTS: usize = 256;
const MAX_EVENT_BYTES: usize = 256 * 1024;
const HOLD_TIMEOUT: Duration = Duration::from_secs(1);
mod capture;

pub(in crate::modules::pty) struct NativeModel {
    search: Option<Search>,
    pub terminal: Terminal,
    render: RenderBridge,
    size: (u16, u16),
    held_until: Option<Instant>,
    events: VecDeque<(usize, Value)>,
    event_start: u64,
    event_delivery: Option<(u64, usize)>,
    event_bytes: usize,
    overflow: usize,
    selection_seq: u32,
    search_generation: u32,
    search_changed: bool,
    presented: Option<(Cursor, Value)>,
}

// All Ghostty objects, including the terminal's search and tracked refs, are
// owned by this state. The session mutex serializes every call (including
// callbacks), and only owned Rust data leaves that mutex.
unsafe impl Send for NativeModel {}

impl NativeModel {
    pub fn new(
        cols: u16,
        rows: u16,
        colors: Option<TerminalColors>,
        blocks: bool,
    ) -> Result<Self, String> {
        Self::validate_size(cols, rows)?;
        let mut terminal = Terminal::new(cols, rows, DEFAULT_SCROLLBACK).map_err(error)?;
        terminal.enable_markers(blocks);
        let mut model = Self {
            search: None,
            terminal,
            render: RenderBridge::new().map_err(error)?,
            size: (cols, rows),
            held_until: None,
            events: VecDeque::new(),
            event_start: 1,
            event_delivery: None,
            event_bytes: 0,
            overflow: 0,
            selection_seq: 0,
            search_generation: 0,
            search_changed: true,
            presented: None,
        };
        if let Some(colors) = colors {
            model.set_colors(colors)?;
        }
        Ok(model)
    }

    pub fn grid(&self) -> (u16, u16) {
        self.size
    }

    fn validate_size(cols: u16, rows: u16) -> Result<(), String> {
        if cols == 0 || rows == 0 || usize::from(cols) * usize::from(rows) > MAX_CELLS {
            return Err("Invalid native terminal dimensions".into());
        }
        Ok(())
    }

    pub fn set_colors(&mut self, colors: TerminalColors) -> Result<(), String> {
        self.terminal
            .set_colors(colors.foreground, colors.background, colors.cursor)
            .map_err(error)?;
        self.terminal.set_palette(&colors.palette).map_err(error)
    }

    pub fn resize(
        &mut self,
        cols: u16,
        rows: u16,
        width: u16,
        height: u16,
    ) -> Result<(), NativeFailure> {
        Self::validate_size(cols, rows).map_err(NativeFailure::Request)?;
        if width != 0 && height != 0 {
            self.terminal
                .resize_pixels(cols, rows, u32::from(width), u32::from(height))
                .map_err(NativeFailure::fault)?;
        } else {
            self.terminal
                .resize(cols, rows)
                .map_err(NativeFailure::fault)?;
        }
        self.size = (cols, rows);
        self.search_changed = true;
        Ok(())
    }

    pub fn feed(&mut self, bytes: &[u8], output: &OutputQueue) -> Vec<u8> {
        output.record_raw(bytes);
        self.terminal.write(bytes);
        let now = Instant::now();
        let was_held = self.held_until.is_some();
        let replies = self.take_effects(output, now);
        if was_held || self.held_until.is_some() {
            self.dirty(output, now);
        } else {
            output.dirty_native_output(now, bytes.len());
        }
        replies
    }

    pub fn collect_effects(&mut self, output: &OutputQueue) -> Vec<u8> {
        let now = Instant::now();
        let replies = self.take_effects(output, now);
        self.dirty(output, now);
        replies
    }

    fn take_effects(&mut self, output: &OutputQueue, now: Instant) -> Vec<u8> {
        let (events, dropped) = self.terminal.take_events();
        if !events.is_empty() {
            self.retire_events(output);
        }
        self.overflow = self.overflow.saturating_add(dropped);
        for event in events {
            self.apply_event(event, now);
        }
        self.search_changed = true;
        self.terminal.take_replies()
    }

    pub fn dirty(&self, output: &OutputQueue, now: Instant) {
        output.dirty_native(self.held_until.map_or(now, |until| until.max(now)));
    }

    fn apply_event(&mut self, event: TerminalEvent, now: Instant) {
        let bytes;
        let value = match event {
            TerminalEvent::RenderHold(held) => {
                if held {
                    self.held_until.get_or_insert(now + HOLD_TIMEOUT);
                } else {
                    self.held_until = None;
                }
                return;
            }
            TerminalEvent::Reset => {
                self.held_until = None;
                bytes = 0;
                json!({"type":"screen-cleared"})
            }
            TerminalEvent::ScreenCleared => {
                bytes = 0;
                json!({"type":"screen-cleared"})
            }
            TerminalEvent::Bell => {
                bytes = 0;
                json!({"type":"bell"})
            }
            TerminalEvent::Title(title) => {
                bytes = title.len();
                json!({"type":"title","title":String::from_utf8_lossy(&title)})
            }
            TerminalEvent::Pwd(pwd) => {
                bytes = pwd.len();
                json!({"type":"pwd","uri":String::from_utf8_lossy(&pwd)})
            }
            TerminalEvent::SemanticPrompt {
                kind,
                prompt_kind,
                command,
                exit_code,
                marker,
                block_input,
                ..
            } => {
                bytes = command.len();
                let mut value = match kind {
                    1 if prompt_kind == 2 => json!({"type":"prompt-continuation"}),
                    1 if prompt_kind == 0 => json!({"type":"prompt-start"}),
                    2 => json!({"type":"prompt-end","blockInput":block_input}),
                    3 => json!({"type":"end-of-input","command":String::from_utf8_lossy(&command)}),
                    4 => json!({"type":"end-of-command","exitCode":exit_code}),
                    _ => return,
                };
                if let Some(marker) = marker {
                    value["marker"] = json!(marker);
                }
                value
            }
        };
        if self.events.len() < MAX_EVENTS && bytes <= MAX_EVENT_BYTES - self.event_bytes {
            self.events.push_back((bytes, value));
            self.event_bytes += bytes;
        } else {
            self.overflow = self.overflow.saturating_add(1);
        }
    }

    fn retire_events(&mut self, output: &OutputQueue) {
        if let Some((end, count)) = self.event_delivery {
            if output.native_acknowledged() >= end {
                for (bytes, _) in self.events.drain(..count) {
                    self.event_bytes -= bytes;
                }
                self.event_start += count as u64;
                self.event_delivery = None;
            }
        }
    }

    pub fn intent(&mut self, intent: NativeIntent) -> Result<Option<String>, NativeFailure> {
        match intent {
            NativeIntent::ScrollBy { lines } => self
                .terminal
                .scroll_by(lines)
                .map_err(NativeFailure::fault)?,
            NativeIntent::ScrollTo { offset } => self
                .terminal
                .scroll_to(offset as usize)
                .map_err(NativeFailure::fault)?,
            NativeIntent::Clear => self.terminal.clear().map_err(NativeFailure::fault)?,
            NativeIntent::Cursor { style, blinking } => self
                .terminal
                .set_cursor_options(&style, blinking)
                .map_err(NativeFailure::view)?,
            NativeIntent::PixelSize {
                width_px,
                height_px,
            } => {
                if width_px > 100_000 || height_px > 100_000 {
                    return Err(NativeFailure::request(
                        "Invalid native terminal pixel dimensions",
                    ));
                }
                self.terminal
                    .set_pixel_size(width_px, height_px)
                    .map_err(NativeFailure::fault)?;
            }
            NativeIntent::Search { query } => {
                if query.len() > 4096 {
                    return Err(NativeFailure::request("Terminal search query is too long"));
                }
                if query.is_empty() {
                    self.search = None;
                } else {
                    if self.search.is_none() {
                        self.search =
                            Some(Search::new(&mut self.terminal).map_err(NativeFailure::fault)?);
                    }
                    self.search
                        .as_mut()
                        .expect("search")
                        .set_needle(&query)
                        .map_err(NativeFailure::fault)?;
                }
                self.search_generation = self.search_generation.wrapping_add(1);
            }
            NativeIntent::SearchSelect { direction } => {
                if let Some(search) = &mut self.search {
                    search
                        .select(matches!(direction, SearchDirection::Next))
                        .map_err(NativeFailure::fault)?;
                }
            }
            NativeIntent::Selection { selection, seq } => {
                if seq < self.selection_seq {
                    return Ok(None);
                }
                let rectangular = selection
                    .as_ref()
                    .is_some_and(|selection| selection.rectangular);
                // The frontend continues dragging from the first pin after a frame.
                // Only order the endpoints when extracting text.
                let range =
                    selection.map(|selection| (selection.anchor.into(), selection.focus.into()));
                if self.terminal.select_rectangle(range, rectangular).is_err() {
                    // The frontend may still have the previous viewport after a
                    // prune or resize. Clear an obsolete selection.
                    self.terminal.select(None).map_err(NativeFailure::fault)?;
                }
                self.selection_seq = seq;
            }
            NativeIntent::Text {
                anchor,
                focus,
                rectangular,
            } => {
                let rectangular = rectangular.unwrap_or(false);
                let (start, end) = ordered(anchor.into(), focus.into(), rectangular);
                return self.read_text(start, end, rectangular).map(Some);
            }
            NativeIntent::MarkerText {
                start_marker,
                end_marker,
            } => {
                return self.read_marker_text(start_marker, end_marker);
            }
            NativeIntent::Lines { first, last } => {
                let (cols, rows) = self.size;
                let (_, history) = self
                    .terminal
                    .scroll_position()
                    .map_err(NativeFailure::fault)?;
                let last = last.min((history + usize::from(rows) - 1) as u32);
                let count = last.saturating_sub(first) as usize + 1;
                if count > 128 || count * usize::from(cols) > 32_768 {
                    return Err(NativeFailure::request("Terminal line range is too large"));
                }
                let lines = (first..=last)
                    .map(|row| {
                        (0..cols)
                            .map(|col| self.terminal.cell_text(Cell { row, col }))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(NativeFailure::view)?;
                return serde_json::to_string(&lines)
                    .map(Some)
                    .map_err(NativeFailure::fault);
            }
            NativeIntent::Tail { lines } => {
                let (_, history) = self
                    .terminal
                    .scroll_position()
                    .map_err(NativeFailure::fault)?;
                let (cols, rows) = self.size;
                let end = (history + usize::from(rows)) as u32;
                let count = lines.min(300).min((1024 * 1024) / u32::from(cols));
                if count == 0 {
                    return Ok(Some(String::new()));
                }
                let text = self.read_text(
                    Cell {
                        row: end.saturating_sub(count),
                        col: 0,
                    },
                    Cell {
                        row: end - 1,
                        col: cols - 1,
                    },
                    false,
                )?;
                return Ok(Some(text.trim_end().to_owned()));
            }
            NativeIntent::Markers { enabled } => self.terminal.enable_markers(enabled),
            NativeIntent::Scrollback { lines } => self
                .terminal
                .set_scrollback_limits(8 * 1024 * 1024, (lines as usize).min(1_000_000))
                .map_err(NativeFailure::fault)?,
        };
        self.search_changed = true;
        Ok(None)
    }

    fn read_text(
        &self,
        start: Cell,
        end: Cell,
        rectangular: bool,
    ) -> Result<String, NativeFailure> {
        if (end.row - start.row) as usize * usize::from(self.size.0) > 1024 * 1024 {
            return Err(NativeFailure::request("Terminal text range is too large"));
        }
        let bytes = self
            .terminal
            .text_rectangle(start, end, rectangular)
            .map_err(NativeFailure::view)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn read_marker_text(
        &self,
        start_id: u32,
        end_id: Option<u32>,
    ) -> Result<Option<String>, NativeFailure> {
        if self
            .terminal
            .alternate_screen()
            .map_err(NativeFailure::fault)?
        {
            return Ok(None);
        }
        let markers = self.terminal.marker_positions();
        let find = |id| {
            markers
                .iter()
                .find(|(marker, _)| *marker == id)
                .map(|(_, cell)| *cell)
        };
        let Some(start) = find(start_id) else {
            return Ok(None);
        };
        let mut end = if let Some(id) = end_id {
            let Some(end) = find(id) else {
                return Ok(None);
            };
            if (start.row, start.col) >= (end.row, end.col) {
                return Ok(Some(String::new()));
            }
            end
        } else {
            let (_, history) = self
                .terminal
                .scroll_position()
                .map_err(NativeFailure::fault)?;
            let (_, cursor_row) = self
                .terminal
                .cursor_position()
                .map_err(NativeFailure::fault)?;
            Cell {
                row: history as u32 + u32::from(cursor_row),
                col: self.size.0,
            }
        };
        if end.col == 0 {
            let Some(previous_row) = end.row.checked_sub(1) else {
                return Ok(Some(String::new()));
            };
            end.row = previous_row;
            end.col = self.size.0;
        }
        end.col -= 1;
        if end.row < start.row {
            return Ok(Some(String::new()));
        }
        self.read_text(start, end, false).map(Some)
    }
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn ordered(mut start: Cell, mut end: Cell, rectangular: bool) -> (Cell, Cell) {
    if (start.row, start.col) > (end.row, end.col) {
        std::mem::swap(&mut start, &mut end);
    }
    if rectangular && start.col > end.col {
        std::mem::swap(&mut start.col, &mut end.col);
    }
    (start, end)
}

#[cfg(test)]
#[path = "../tests/native_model.rs"]
mod tests;
