import { imageDecoder } from "./imageDecoder";
import type { TyllerGhosttyLoadOptions, TyllerGhosttyWasmExports } from "./types";
import { textDecoder, validateRange } from "./wasmDecoders";

export const ADAPTED_GHOSTTY_COMMIT =
  "58deb5fb92503433c9da25047f9e7932b0ef1a2c";
export const ADAPTED_RESTTY_COMMIT =
  "7700b14a7643ba9240818209ef1e0aa90d83ad77";
export const ADAPTED_GHOSTTY_WASM_SHA256 =
  "0838c77e4e1a7a445f06c2c9d659e3128b9adcd4c02bda9a34addae4e1808f64";

export const ADAPTED_GHOSTTY_SCALAR_WASM_SHA256 =
  "471747b01388ebbe0e3d8e93041930bdb312902f373a065c7f5a13b6946bcd98";

let wasmSimdAvailable: boolean | undefined;

export function supportsWasmSimd(): boolean {
  if (wasmSimdAvailable !== undefined) return wasmSimdAvailable;
  try {
    wasmSimdAvailable = WebAssembly.validate(Uint8Array.from([
      0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x05, 0x01, 0x60,
      0x00, 0x01, 0x7b, 0x03, 0x02, 0x01, 0x00, 0x0a, 0x08, 0x01, 0x06, 0x00,
      0x41, 0x00, 0xfd, 0x0f, 0x0b,
    ]));
  } catch {
    wasmSimdAvailable = false;
  }
  return wasmSimdAvailable;
}
export const RECLAIM_DELAY_MS = 250;

export const requiredExports = [
  "memory",
  "restty_kitty_placement_count",
  "restty_kitty_revision",
  "restty_kitty_placements_ptr",
  "restty_kitty_placement_stride",
  "restty_create_with_limits",
  "restty_destroy",
  "restty_set_scrollback_limits",
  "restty_scrollback_page_bytes",
  "restty_write",
  "restty_resize",
  "restty_set_pixel_size",
  "restty_render_update",
  "restty_render_release",
  "restty_render_compact",
  "restty_cell_capacity",
  "restty_row_capacity",
  "restty_render_reset_count",
  "restty_alloc",
  "restty_free",
  "restty_output_ptr",
  "restty_output_len",
  "restty_output_consume",
  "restty_events_ptr",
  "restty_events_len",
  "restty_events_consume",
  "restty_take_dropped_events",
  "restty_scroll_viewport",
  "restty_scroll_viewport_to",
  "restty_scrollbar_total",
  "restty_scrollbar_offset",
  "restty_scrollbar_len",
  "restty_active_cursor_x",
  "restty_active_cursor_y",
  "restty_selection_set",
  "restty_semantic_markers_enable",
  "restty_semantic_marker_line",
  "restty_semantic_marker_column",
  "restty_semantic_marker_count",
  "restty_text_range_prepare",
  "restty_selection_clear",
  "restty_selection_active",
  "restty_selection_start_line",
  "restty_selection_start_col",
  "restty_selection_end_line",
  "restty_selection_end_col",
  "restty_selection_rectangular",
  "restty_selection_text_prepare",
  "restty_selection_text_ptr",
  "restty_selection_text_len",
  "restty_set_default_colors",
  "restty_set_palette",
  "restty_reset_palette",
  "restty_mode",
  "restty_mode_bits",
  "restty_kitty_keyboard_flags",
  "restty_set_cursor_options",
  "restty_encode_key",
  "restty_key_output_ptr",
  "restty_key_output_len",
  "restty_search_set_query",
  "restty_search_clear",
  "restty_search_step",
  "restty_search_status_ptr",
  "restty_search_viewport_match_count",
  "restty_search_viewport_matches_ptr",
  "restty_search_select_next",
  "restty_search_select_prev",
  "restty_rows",
  "restty_cols",
  "restty_cell_codepoints_ptr",
  "restty_cell_content_tags_ptr",
  "restty_cell_wide_ptr",
  "restty_cell_flags_ptr",
  "restty_cell_style_flags_ptr",
  "restty_cell_underline_styles_ptr",
  "restty_cell_link_ids_ptr",
  "restty_cell_fg_rgba_ptr",
  "restty_cell_bg_rgba_ptr",
  "restty_cell_ul_rgba_ptr",
  "restty_cell_grapheme_offsets_ptr",
  "restty_cell_grapheme_lengths_ptr",
  "restty_grapheme_buffer_ptr",
  "restty_grapheme_buffer_len",
  "restty_row_selection_start_ptr",
  "restty_row_selection_end_ptr",
  "restty_row_wrapped_ptr",
  "restty_row_dirty_ptr",
  "restty_damage_full",
  "restty_cursor_info_ptr",
  "restty_link_offsets_ptr",
  "restty_link_lengths_ptr",
  "restty_link_buffer_ptr",
  "restty_link_count",
  "restty_link_buffer_len",
  "restty_set_render_format",
  "restty_render_format",
  "restty_gpu_cell_stride",
  "restty_gpu_cells_ptr",
  "restty_gpu_any_dirty",
  "restty_gpu_epoch",
  "restty_gpu_blinking_cells",
  "restty_gpu_glyph_count",
  "restty_gpu_glyph_overflow",
  "restty_gpu_new_glyphs_ptr",
  "restty_gpu_new_glyphs_len",
  "restty_gpu_glyphs_ack",
  "restty_gpu_glyphs_ptr",
  "restty_gpu_glyphs_len",
  "restty_line_cells_prepare",
  "restty_line_cells_ptr",
  "restty_line_cells_len",
  "restty_line_cells_release",
] as const;

export type MemoryHolder = { current: WebAssembly.Memory | null; allocate?: (len: number) => number };

/**
 * A page that drops a large WebAssembly memory may not collect it for a long
 * time: in WKWebView the memory stayed resident for over ten seconds on an
 * idle page. Creating even a one-page memory makes WebKit and V8 run a
 * collection, which frees every dropped instance.
 */
export function hintGarbageCollection(): void {
  try {
    new WebAssembly.Memory({ initial: 1 });
  } catch {
    // Best effort: the dropped memory is still freed by the next collection.
  }
}

export function unrefTimer(timer: ReturnType<typeof setTimeout>): void {
  if (typeof timer === "object" && timer !== null && "unref" in timer) {
    (timer as { unref(): void }).unref();
  }
}

export function defaultInstantiate(
  module: WebAssembly.Module,
  imports: WebAssembly.Imports,
): WebAssembly.Instance {
  return new WebAssembly.Instance(module, imports);
}

export async function compileBytes(bytes: ArrayBuffer): Promise<WebAssembly.Module> {
  if (bytes.byteLength === 0) {
    throw new Error("Adapted Ghostty WASM is empty");
  }
  return WebAssembly.compile(bytes);
}

/**
 * Growing by zero pages detaches the current `ArrayBuffer`, so a view retained
 * past disposal reads as empty instead of exposing a dead terminal's cells, and
 * JavaScriptCore no longer lets it pin the memory.
 */
export function detachMemoryViews(memory: WebAssembly.Memory): void {
  try {
    memory.grow(0);
  } catch {
    // Best effort: the memory is unreachable once the instance is dropped.
  }
}

export function instantiateCore(module: WebAssembly.Module, options: TyllerGhosttyLoadOptions) {
    const holder: MemoryHolder = { current: null };
    const instantiate = options.instantiate ?? defaultInstantiate;
    const raw = instantiate(module, createImports(holder, options));
    const exports = raw.exports as TyllerGhosttyWasmExports;
    if (!(exports.memory instanceof WebAssembly.Memory)) {
      throw new Error("Adapted Ghostty WASM does not export its memory");
    }
    holder.current = exports.memory;
    holder.allocate = exports.restty_alloc;
    return { holder, exports };
}

function createImports(
  holder: MemoryHolder,
  options: TyllerGhosttyLoadOptions,
): WebAssembly.Imports {
  return {
    env: {
      decode_image: imageDecoder(holder),
      log: (pointer: number, length: number) => {
        const memory = holder.current;
        if (!memory || pointer <= 0 || length <= 0) return;
        validateRange(memory.buffer, pointer, length);
        options.log?.(
          textDecoder.decode(new Uint8Array(memory.buffer, pointer, length)),
        );
      },
    },
  };
}

export async function fetchModule(wasmPath?: string): Promise<WebAssembly.Module> {
  const path =
    wasmPath ?? (supportsWasmSimd()
      ? new URL("../../adapted/ghostty-vt.wasm", import.meta.url).href
      : new URL("../../adapted/ghostty-vt-scalar.wasm", import.meta.url).href);
  const response = await fetch(path);
  if (!response.ok) {
    throw new Error(
      `Failed to fetch adapted Ghostty WASM: ${response.status} ${response.statusText}`,
    );
  }
  const fallback = response.clone();
  try {
    return await WebAssembly.compileStreaming(response);
  } catch {
    return compileBytes(await fallback.arrayBuffer());
  }
}
