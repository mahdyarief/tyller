import { NO_IMAGES, readInlineImages, STRIDE } from "../inlineImages";
import type { TyllerGhosttyWasmExports } from "./types";

export class InlineImages {
  current = NO_IMAGES;
  private revision = -1;
  private resets = -1;

  update(wasm: TyllerGhosttyWasmExports, handle: number) {
    const count = wasm.restty_kitty_placement_count(handle);
    if (!count) {
      this.clear();
      return;
    }
    const revision = wasm.restty_kitty_revision(handle);
    const resets = wasm.restty_render_reset_count(handle);
    if (this.revision === revision && this.resets === resets) return;
    this.revision = revision;
    this.resets = resets;
    this.current =
      wasm.restty_kitty_placement_stride() === STRIDE
        ? readInlineImages(
            new DataView(wasm.memory.buffer),
            wasm.restty_kitty_placements_ptr(handle),
            count,
          )
        : NO_IMAGES;
  }

  clear() {
    this.revision = -1;
    this.current = NO_IMAGES;
  }
}
