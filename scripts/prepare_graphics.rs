// rustc --edition 2024 scripts/prepare_graphics.rs -o prepare-graphics
#[path = "../src-tauri/crates/tyller-vt-sys/graphics.rs"]
mod graphics;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let source = args.next().expect("verified libghostty source");
    let dest = args.next().expect("new Zig dependency path");
    let dest = std::path::Path::new(&dest);
    assert!(!dest.exists(), "use a fresh output directory");
    graphics::stage(std::path::Path::new(&source), dest);
    let path = dest.join("src/terminal/kitty/graphics_image.zig");
    let text = std::fs::read_to_string(&path).unwrap();
    let start = text
        .find("        // Decompress the data if it is compressed.")
        .unwrap();
    let end = text.find("        // Validate our dimensions.").unwrap();
    // The JS host returns a restty_alloc buffer from this instance's wasm_allocator.
    let decode = r#"        if (img.format == .png or img.compression == .zlib_deflate) {
            const Host = struct {
                extern "env" fn decode_image(data: [*]const u8, len: usize, png: bool, zlib: bool, info: *[3]u32) usize;
            };
            var info = [3]u32{ img.width, img.height, 0 };
            const ptr = Host.decode_image(self.data.items.ptr, self.data.items.len, img.format == .png, img.compression == .zlib_deflate, &info);
            if (ptr == 0 or info[2] == 0 or info[2] > max_size) return error.InvalidData;
            self.data.deinit(alloc);
            self.data = .fromOwnedSlice(@as([*]u8, @ptrFromInt(ptr))[0..info[2]]);
            img.width = info[0];
            img.height = info[1];
            img.compression = .none;
            if (img.format == .png) img.format = .rgba;
        }

"#;
    std::fs::write(
        path,
        format!("{}{}{}", &text[..start], decode, &text[end..]),
    )
    .unwrap();
}
