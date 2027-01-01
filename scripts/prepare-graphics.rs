// rustc --edition 2024 scripts/prepare-graphics.rs -o prepare-graphics
#[path = "../src-tauri/crates/tyller-vt-sys/graphics.rs"]
mod graphics;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let source = args.next().expect("verified libghostty source");
    let dest = args.next().expect("new Zig dependency path");
    let dest = std::path::Path::new(&dest);
    assert!(!dest.exists(), "use a fresh output directory");
    graphics::stage(std::path::Path::new(&source), dest);
}
