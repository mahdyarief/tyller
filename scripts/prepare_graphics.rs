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
    // The two delivered WASM modules share a compressed size budget.
    // Keep Wuffs out of both. Raw RGB/RGBA remain available in either.
    let path = dest.join("src/terminal/kitty/graphics_image.zig");
    let text = std::fs::read_to_string(&path).unwrap();
    let branch = ".zlib_deflate => self.decompressZlib(alloc),";
    assert_eq!(text.matches(branch).count(), 1);
    std::fs::write(path, text.replace(branch, ".zlib_deflate => if (comptime builtin.target.os.tag == .freestanding) error.UnsupportedFormat else self.decompressZlib(alloc),")).unwrap();
}
