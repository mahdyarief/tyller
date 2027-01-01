// Both builds use the same pinned libghostty source. Its storage option
// caps completed pixel bytes only. Bound pending chunks, zlib output and
// counts too, before a render iterator or host allocation can see them.
use std::{fs, path::Path};

pub fn stage(source: &Path, dest: &Path) {
    copy(source, dest);
    let terminal = dest.join("src/terminal");
    // Freestanding normally disables graphics for lack of a clock. We
    // only use static placements and never tick the animation clock.
    replace(
        &terminal.join("build_options.zig"),
        "if (target.os.tag == .freestanding) return false;",
        "_ = target;",
    );
    let kitty = terminal.join("kitty");
    let image = kitty.join("graphics_image.zig");
    replace(
        &image,
        "const max_size = 400 * 1024 * 1024; // 400MB",
        "const max_size = 2 * 1024 * 1024;",
    );
    replace(
        &image,
        "const max_dimension = 10000;",
        "const max_dimension = 8192;",
    );
    replace(
        &image,
        "// Verify our capabilities and limits allow this.",
        "if (comptime builtin.target.os.tag == .freestanding) return error.UnsupportedMedium;",
    );
    let storage = kitty.join("graphics_storage.zig");
    replace(
        &storage,
        "const new_len = img.data.len();",
        r#"if (self.images.count() >= 256 and !self.images.contains(img.id)) return error.OutOfMemory;
        const new_len = img.data.len();"#,
    );
    replace(
        &storage,
        "const gop = try self.placements.getOrPut(alloc, key);",
        r#"if (self.placements.count() >= 256 and !self.placements.contains(key)) return error.OutOfMemory;
        const gop = try self.placements.getOrPut(alloc, key);"#,
    );
    replace(
        &kitty.join("graphics_exec.zig"),
        "var quiet = cmd.quiet;",
        r#"switch (cmd.control) {
        .transmit_animation_frame, .control_animation, .compose_animation => return null,
        else => {},
    }
    var quiet = cmd.quiet;"#,
    );
}

fn replace(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).expect("read pinned VT source");
    assert_eq!(
        text.matches(from).count(),
        1,
        "review graphics patch for {}",
        path.display()
    );
    fs::write(path, text.replace(from, to)).expect("stage VT graphics changes");
}

fn copy(source: &Path, dest: &Path) {
    fs::create_dir_all(dest).expect("create private VT source directory");
    for entry in fs::read_dir(source).expect("read VT source") {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some(".git" | ".zig-cache" | "zig-out" | "zig-pkg")
        ) {
            continue;
        }
        let ty = entry.file_type().unwrap();
        let target = dest.join(name);
        if ty.is_dir() {
            copy(&entry.path(), &target);
        }
        if ty.is_file() {
            fs::copy(entry.path(), target).expect("stage VT source");
        }
    }
}
