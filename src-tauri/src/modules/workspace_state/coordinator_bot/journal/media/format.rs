use super::MAX_IMAGE;

pub(super) fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() > MAX_IMAGE {
        return None;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut chunks = &bytes[8..];
        let mut first = true;
        let mut pixels = false;
        loop {
            let size = u32::from_be_bytes(chunks.get(..4)?.try_into().ok()?) as usize;
            let kind = chunks.get(4..8)?;
            if size > MAX_IMAGE || first && (kind != b"IHDR" || size != 13) {
                return None;
            }
            chunks = chunks.get(size + 12..)?;
            match kind {
                b"IHDR" if !first => return None,
                b"acTL" | b"fcTL" | b"fdAT" => return None,
                b"IDAT" => pixels |= size > 0,
                b"IEND" => {
                    if size != 0 || !chunks.is_empty() || !pixels {
                        return None;
                    }
                    break;
                }
                _ => {}
            }
            first = false;
        }
        let decoder = png::Decoder::new(bytes);
        let reader = decoder.read_info().ok()?;
        let (w, h) = reader.info().size();
        return ((1..=2048).contains(&w) && (1..=2048).contains(&h)).then_some("image/png");
    }
    jpeg(bytes).then_some("image/jpeg")
}

fn jpeg(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes
        .strip_prefix(&[255, 216])
        .and_then(|b| b.strip_suffix(&[255, 217]))
    else {
        return false;
    };
    let mut frame = false;
    while let [255, marker, hi, lo, ..] = rest {
        let len = usize::from(u16::from_be_bytes([*hi, *lo]));
        if len < 2 || len + 2 > rest.len() {
            return false;
        }
        match marker {
            0xc0..=0xc2 => {
                if frame || len < 11 || rest[4] != 8 || len != 8 + 3 * usize::from(rest[9]) {
                    return false;
                }
                for dim in [5, 7] {
                    if !(1..=2048).contains(&u16::from_be_bytes([rest[dim], rest[dim + 1]])) {
                        return false;
                    }
                }
                frame = true;
            }
            0xda => return frame && len >= 8 && rest.len() > len + 2,
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return false,
        }
        rest = &rest[len + 2..];
    }
    false
}
