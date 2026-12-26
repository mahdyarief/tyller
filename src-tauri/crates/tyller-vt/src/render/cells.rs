//! Unpacks a native cell.

use std::ffi::CStr;
use std::sync::OnceLock;

use tyller_vt_sys::*;

use super::RenderError;

pub(super) struct CellInfo {
    pub(super) content: GhosttyCellContentTag,
    pub(super) wide: GhosttyCellWide,
    pub(super) codepoint: u32,
    pub(super) style_id: u16,
    pub(super) hyperlink: bool,
}

pub(super) struct CellLayout {
    content_tag: Bits,
    content: Bits,
    codepoint: Bits,
    cluster_base: Bits,
    wide: Bits,
    style_id: Bits,
    hyperlink: Bits,
}

impl CellLayout {
    pub(super) fn linked() -> Result<&'static Self, RenderError> {
        static LAYOUT: OnceLock<Option<CellLayout>> = OnceLock::new();
        LAYOUT
            .get_or_init(|| {
                // Ghostty owns the static, NUL-terminated ABI descriptor.
                let manifest = unsafe { ghostty_type_json() };
                if manifest.is_null() {
                    return None;
                }
                let manifest = unsafe { CStr::from_ptr(manifest) };
                let json: serde_json::Value = serde_json::from_slice(manifest.to_bytes()).ok()?;
                let cell = &json["types"]["GhosttyCell"];
                if cell["underlying"].as_str()? != "u64" {
                    return None;
                }
                let bits = &cell["bits"];
                let arms = &bits["content"]["arms"];
                Some(Self {
                    content_tag: Bits::parse(&bits["content_tag"], 32)?,
                    content: Bits::parse(&bits["content"], 32)?,
                    codepoint: Bits::parse(&arms["CODEPOINT"]["bits"]["codepoint"], 32)?,
                    cluster_base: Bits::parse(
                        &arms["CODEPOINT_GRAPHEME"]["bits"]["codepoint"],
                        32,
                    )?,
                    wide: Bits::parse(&bits["wide"], 32)?,
                    style_id: Bits::parse(&bits["style_id"], 16)?,
                    hyperlink: Bits::parse(&bits["hyperlink"], 1)?,
                })
            })
            .as_ref()
            .ok_or(RenderError(GHOSTTY_UNSUPPORTED))
    }

    pub(super) fn decode(&self, raw: GhosttyCell) -> CellInfo {
        let content = self.content_tag.get(raw) as GhosttyCellContentTag;
        let codepoint = match content {
            GHOSTTY_CELL_CONTENT_CODEPOINT => self.codepoint.get(self.content.get(raw)),
            GHOSTTY_CELL_CONTENT_CODEPOINT_GRAPHEME => self.cluster_base.get(self.content.get(raw)),
            _ => 0,
        };
        CellInfo {
            content,
            wide: self.wide.get(raw) as GhosttyCellWide,
            codepoint: codepoint as u32,
            style_id: self.style_id.get(raw) as u16,
            hyperlink: self.hyperlink.get(raw) != 0,
        }
    }
}

struct Bits {
    shift: u32,
    mask: u64,
}

impl Bits {
    fn parse(field: &serde_json::Value, max_width: u64) -> Option<Self> {
        let shift = field["lsb"].as_u64()?;
        let width = field["width"].as_u64()?;
        if width == 0 || width > max_width || shift > 64 - width {
            return None;
        }
        Some(Self {
            shift: shift as u32,
            mask: (1u64 << width) - 1,
        })
    }

    pub(super) fn get(&self, value: u64) -> u64 {
        (value >> self.shift) & self.mask
    }
}

impl CellInfo {
    pub(super) fn bg_only(&self) -> bool {
        matches!(
            self.content,
            GHOSTTY_CELL_CONTENT_BG_COLOR_PALETTE | GHOSTTY_CELL_CONTENT_BG_COLOR_RGB
        )
    }
}
