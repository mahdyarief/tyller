import type {
  TyllerGhosttyGpuRenderState,
  TyllerGhosttyLine,
  TyllerGhosttyRenderBase,
  TyllerGhosttyRenderState,
  TyllerGhosttyWasmExports,
  TypedArray,
  TypedArrayConstructor,
  ViewCacheEntry,
} from "./types";
import { GPU_CELL_BYTES, GPU_CELL_WORDS } from "./gpuCells";
import { GpuGlyphBatch } from "./gpuGlyphs";
import { createViewCacheEntry, getCachedView } from "./viewCache";
import {
  CURSOR_BYTES, LINE_CHUNK_LINES, type RecordViewHolder, checkResult,
  decodeCursorStyle, decodeLines, emptyBytes, emptyGlyphs, emptyUint32,
  getRecordView, textDecoder, validateCellIndex, validateDimensions, validateRange,
} from "./wasmDecoders";

export type RenderViewCache = {
  readonly codepoints: ViewCacheEntry<Uint32Array>;
  readonly contentTags: ViewCacheEntry<Uint8Array>;
  readonly widths: ViewCacheEntry<Uint8Array>;
  readonly cellFlags: ViewCacheEntry<Uint16Array>;
  readonly styleFlags: ViewCacheEntry<Uint16Array>;
  readonly underlineStyles: ViewCacheEntry<Uint8Array>;
  readonly linkIds: ViewCacheEntry<Uint32Array>;
  readonly foregroundRgba: ViewCacheEntry<Uint8Array>;
  readonly backgroundRgba: ViewCacheEntry<Uint8Array>;
  readonly underlineRgba: ViewCacheEntry<Uint8Array>;
  readonly graphemeOffsets: ViewCacheEntry<Uint32Array>;
  readonly graphemeLengths: ViewCacheEntry<Uint32Array>;
  readonly graphemeCodepoints: ViewCacheEntry<Uint32Array>;
  readonly selectionStarts: ViewCacheEntry<Int16Array>;
  readonly selectionEnds: ViewCacheEntry<Int16Array>;
  readonly rowWrapped: ViewCacheEntry<Uint8Array>;
  readonly dirtyRows: ViewCacheEntry<Uint8Array>;
  readonly linkOffsets: ViewCacheEntry<Uint32Array>;
  readonly linkLengths: ViewCacheEntry<Uint32Array>;
  readonly linkBytes: ViewCacheEntry<Uint8Array>;
  readonly gpuCells: ViewCacheEntry<Uint8Array>;
  readonly gpuCellWords: ViewCacheEntry<Uint32Array>;
  readonly gpuNewGlyphs: ViewCacheEntry<Uint32Array>;
  readonly gpuAllGlyphs: ViewCacheEntry<Uint32Array>;
};

export function clearRenderViewCache(cache: RenderViewCache): void {
  for (const entry of Object.values(cache) as ViewCacheEntry<TypedArray>[]) {
    entry.buffer = null;
    entry.view = null;
    entry.pointer = 0;
    entry.length = 0;
  }
}

export function createRenderViewCache(): RenderViewCache {
  return {
    codepoints: createViewCacheEntry(),
    contentTags: createViewCacheEntry(),
    widths: createViewCacheEntry(),
    cellFlags: createViewCacheEntry(),
    styleFlags: createViewCacheEntry(),
    underlineStyles: createViewCacheEntry(),
    linkIds: createViewCacheEntry(),
    foregroundRgba: createViewCacheEntry(),
    backgroundRgba: createViewCacheEntry(),
    underlineRgba: createViewCacheEntry(),
    graphemeOffsets: createViewCacheEntry(),
    graphemeLengths: createViewCacheEntry(),
    graphemeCodepoints: createViewCacheEntry(),
    selectionStarts: createViewCacheEntry(),
    selectionEnds: createViewCacheEntry(),
    rowWrapped: createViewCacheEntry(),
    dirtyRows: createViewCacheEntry(),
    linkOffsets: createViewCacheEntry(),
    linkLengths: createViewCacheEntry(),
    linkBytes: createViewCacheEntry(),
    gpuCells: createViewCacheEntry(),
    gpuCellWords: createViewCacheEntry(),
    gpuNewGlyphs: createViewCacheEntry(),
    gpuAllGlyphs: createViewCacheEntry(),
  };
}

export interface RenderStateContext {
  readonly exports: TyllerGhosttyWasmExports;
  readonly handle: number;
  readonly memory: WebAssembly.Memory;
  readonly cache: RenderViewCache;
  readonly recordView: RecordViewHolder;
}

function getView<T extends TypedArray>(
  ctx: RenderStateContext,
  entry: ViewCacheEntry<T>,
  pointer: number,
  length: number,
  Constructor: TypedArrayConstructor<T>,
): T {
  return getCachedView(entry, ctx.memory.buffer, pointer, length, Constructor);
}

// Empty link and grapheme tables need no pointer call into WASM.
function getOptionalView<T extends TypedArray>(
  ctx: RenderStateContext,
  entry: ViewCacheEntry<T>,
  getPointer: (handle: number) => number,
  length: number,
  Constructor: TypedArrayConstructor<T>,
  empty: T,
): T {
  return length === 0 ? empty : getView(ctx, entry, getPointer(ctx.handle), length, Constructor);
}

export function readPendingGpuGlyphs(ctx: RenderStateContext): GpuGlyphBatch {
  const length = ctx.exports.restty_gpu_new_glyphs_len(ctx.handle);
  if (length === 0) return emptyGlyphs;
  return new GpuGlyphBatch(
    getView(ctx, ctx.cache.gpuNewGlyphs, ctx.exports.restty_gpu_new_glyphs_ptr(ctx.handle), length, Uint32Array),
  );
}

export function readGpuGlyphTable(ctx: RenderStateContext): GpuGlyphBatch {
  const length = ctx.exports.restty_gpu_glyphs_len(ctx.handle);
  if (length === 0) return emptyGlyphs;
  return new GpuGlyphBatch(
    getView(ctx, ctx.cache.gpuAllGlyphs, ctx.exports.restty_gpu_glyphs_ptr(ctx.handle), length, Uint32Array),
  );
}

export function readBufferLines(
  ctx: RenderStateContext,
  cols: number,
  total: number,
  firstLine: number,
  lastLine: number,
): TyllerGhosttyLine[] {
  const lines: TyllerGhosttyLine[] = [];
  const last = Math.min(lastLine, total - 1);
  for (let first = firstLine; first <= last; first += LINE_CHUNK_LINES) {
    const chunkLast = Math.min(last, first + LINE_CHUNK_LINES - 1);
    checkResult(ctx.exports.restty_line_cells_prepare(ctx.handle, first, chunkLast), "read buffer lines");
    const length = ctx.exports.restty_line_cells_len(ctx.handle);
    try {
      if (length === 0) continue;
      const pointer = ctx.exports.restty_line_cells_ptr(ctx.handle);
      validateRange(ctx.memory.buffer, pointer, length * 4);
      decodeLines(new Uint32Array(ctx.memory.buffer, pointer, length), cols, lines);
    } finally {
      ctx.exports.restty_line_cells_release(ctx.handle);
    }
  }
  return lines;
}

export function readCursor(ctx: RenderStateContext): TyllerGhosttyRenderBase["cursor"] {
  const pointer = ctx.exports.restty_cursor_info_ptr(ctx.handle);
  const view = getRecordView(ctx.memory, ctx.recordView, pointer, CURSOR_BYTES);
  return {
    row: view.getUint16(pointer, true),
    column: view.getUint16(pointer + 2, true),
    visible: view.getUint8(pointer + 4) !== 0,
    style: decodeCursorStyle(view.getUint8(pointer + 5)),
    blinking: view.getUint8(pointer + 6) !== 0,
    wideTail: view.getUint8(pointer + 7) !== 0,
    colorRgba: view.getUint32(pointer + 8, true),
  };
}

export function readRenderState(ctx: RenderStateContext): TyllerGhosttyRenderState {
  const rows = ctx.exports.restty_rows(ctx.handle);
  const cols = ctx.exports.restty_cols(ctx.handle);
  validateDimensions(cols, rows);
  const cellCount = rows * cols;
  const graphemeCount = ctx.exports.restty_grapheme_buffer_len(ctx.handle);
  const linkCount = ctx.exports.restty_link_count(ctx.handle);
  const linkBytesLength = ctx.exports.restty_link_buffer_len(ctx.handle);
  return {
    rows, cols, cellCount,
    codepoints: getView(ctx, ctx.cache.codepoints, ctx.exports.restty_cell_codepoints_ptr(ctx.handle), cellCount, Uint32Array),
    contentTags: getView(ctx, ctx.cache.contentTags, ctx.exports.restty_cell_content_tags_ptr(ctx.handle), cellCount, Uint8Array),
    widths: getView(ctx, ctx.cache.widths, ctx.exports.restty_cell_wide_ptr(ctx.handle), cellCount, Uint8Array),
    cellFlags: getView(ctx, ctx.cache.cellFlags, ctx.exports.restty_cell_flags_ptr(ctx.handle), cellCount, Uint16Array),
    styleFlags: getView(ctx, ctx.cache.styleFlags, ctx.exports.restty_cell_style_flags_ptr(ctx.handle), cellCount, Uint16Array),
    underlineStyles: getView(ctx, ctx.cache.underlineStyles, ctx.exports.restty_cell_underline_styles_ptr(ctx.handle), cellCount, Uint8Array),
    linkIds: getView(ctx, ctx.cache.linkIds, ctx.exports.restty_cell_link_ids_ptr(ctx.handle), cellCount, Uint32Array),
    foregroundRgba: getView(ctx, ctx.cache.foregroundRgba, ctx.exports.restty_cell_fg_rgba_ptr(ctx.handle), cellCount * 4, Uint8Array),
    backgroundRgba: getView(ctx, ctx.cache.backgroundRgba, ctx.exports.restty_cell_bg_rgba_ptr(ctx.handle), cellCount * 4, Uint8Array),
    underlineRgba: getView(ctx, ctx.cache.underlineRgba, ctx.exports.restty_cell_ul_rgba_ptr(ctx.handle), cellCount * 4, Uint8Array),
    graphemeOffsets: getView(ctx, ctx.cache.graphemeOffsets, ctx.exports.restty_cell_grapheme_offsets_ptr(ctx.handle), cellCount, Uint32Array),
    graphemeLengths: getView(ctx, ctx.cache.graphemeLengths, ctx.exports.restty_cell_grapheme_lengths_ptr(ctx.handle), cellCount, Uint32Array),
    graphemeCodepoints: getOptionalView(ctx, ctx.cache.graphemeCodepoints, ctx.exports.restty_grapheme_buffer_ptr, graphemeCount, Uint32Array, emptyUint32),
    selectionStarts: getView(ctx, ctx.cache.selectionStarts, ctx.exports.restty_row_selection_start_ptr(ctx.handle), rows, Int16Array),
    selectionEnds: getView(ctx, ctx.cache.selectionEnds, ctx.exports.restty_row_selection_end_ptr(ctx.handle), rows, Int16Array),
    rowWrapped: getView(ctx, ctx.cache.rowWrapped, ctx.exports.restty_row_wrapped_ptr(ctx.handle), rows, Uint8Array),
    dirtyRows: getView(ctx, ctx.cache.dirtyRows, ctx.exports.restty_row_dirty_ptr(ctx.handle), rows, Uint8Array),
    fullDamage: ctx.exports.restty_damage_full(ctx.handle) !== 0,
    linkOffsets: getOptionalView(ctx, ctx.cache.linkOffsets, ctx.exports.restty_link_offsets_ptr, linkCount, Uint32Array, emptyUint32),
    linkLengths: getOptionalView(ctx, ctx.cache.linkLengths, ctx.exports.restty_link_lengths_ptr, linkCount, Uint32Array, emptyUint32),
    linkBytes: getOptionalView(ctx, ctx.cache.linkBytes, ctx.exports.restty_link_buffer_ptr, linkBytesLength, Uint8Array, emptyBytes),
    cursor: readCursor(ctx),
  };
}

export function readGpuRenderState(ctx: RenderStateContext): TyllerGhosttyGpuRenderState {
  const rows = ctx.exports.restty_rows(ctx.handle);
  const cols = ctx.exports.restty_cols(ctx.handle);
  validateDimensions(cols, rows);
  const cellCount = rows * cols;
  const linkCount = ctx.exports.restty_link_count(ctx.handle);
  const linkBytesLength = ctx.exports.restty_link_buffer_len(ctx.handle);
  const cellsPtr = ctx.exports.restty_gpu_cells_ptr(ctx.handle);
  return {
    rows, cols, cellCount,
    epoch: ctx.exports.restty_gpu_epoch(ctx.handle),
    anyDirty: ctx.exports.restty_gpu_any_dirty(ctx.handle) !== 0,
    cellsPtr,
    cellsBytes: getView(ctx, ctx.cache.gpuCells, cellsPtr, cellCount * GPU_CELL_BYTES, Uint8Array),
    cellWords: getView(ctx, ctx.cache.gpuCellWords, cellsPtr, cellCount * GPU_CELL_WORDS, Uint32Array),
    blinkingCells: ctx.exports.restty_gpu_blinking_cells(ctx.handle),
    glyphCount: ctx.exports.restty_gpu_glyph_count(ctx.handle),
    glyphOverflow: ctx.exports.restty_gpu_glyph_overflow(ctx.handle),
    newGlyphs: readPendingGpuGlyphs(ctx),
    linkIds: getView(ctx, ctx.cache.linkIds, ctx.exports.restty_cell_link_ids_ptr(ctx.handle), cellCount, Uint32Array),
    rowWrapped: getView(ctx, ctx.cache.rowWrapped, ctx.exports.restty_row_wrapped_ptr(ctx.handle), rows, Uint8Array),
    dirtyRows: getView(ctx, ctx.cache.dirtyRows, ctx.exports.restty_row_dirty_ptr(ctx.handle), rows, Uint8Array),
    fullDamage: ctx.exports.restty_damage_full(ctx.handle) !== 0,
    linkOffsets: getOptionalView(ctx, ctx.cache.linkOffsets, ctx.exports.restty_link_offsets_ptr, linkCount, Uint32Array, emptyUint32),
    linkLengths: getOptionalView(ctx, ctx.cache.linkLengths, ctx.exports.restty_link_lengths_ptr, linkCount, Uint32Array, emptyUint32),
    linkBytes: getOptionalView(ctx, ctx.cache.linkBytes, ctx.exports.restty_link_buffer_ptr, linkBytesLength, Uint8Array, emptyBytes),
    cursor: readCursor(ctx),
  };
}

export function readGraphemeAt(state: TyllerGhosttyRenderState, cellIndex: number): string {
  const index = validateCellIndex(state, cellIndex);
  const length = state.graphemeLengths[index];
  if (length === 0) {
    const codepoint = state.codepoints[index];
    return codepoint === 0 ? "" : String.fromCodePoint(codepoint);
  }
  const offset = state.graphemeOffsets[index];
  if (offset + length > state.graphemeCodepoints.length) throw new RangeError("Invalid Ghostty grapheme range");
  return String.fromCodePoint(state.codepoints[index], ...state.graphemeCodepoints.subarray(offset, offset + length));
}

export function readHyperlinkAt(state: TyllerGhosttyRenderBase, cellIndex: number): string | null {
  const linkId = state.linkIds[validateCellIndex(state, cellIndex)];
  if (linkId === 0) return null;
  const linkIndex = linkId - 1;
  if (linkIndex >= state.linkOffsets.length) throw new RangeError("Invalid Ghostty hyperlink ID");
  const offset = state.linkOffsets[linkIndex];
  const length = state.linkLengths[linkIndex];
  if (offset + length > state.linkBytes.length) throw new RangeError("Invalid Ghostty hyperlink range");
  return textDecoder.decode(state.linkBytes.subarray(offset, offset + length));
}
