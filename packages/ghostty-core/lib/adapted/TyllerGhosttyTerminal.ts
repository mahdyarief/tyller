import type {
  TyllerGhosttyGpuRenderState, TyllerGhosttyKeyEvent, TyllerGhosttyLine,
  TyllerGhosttyRenderBase, TyllerGhosttyRenderFormat, TyllerGhosttyRenderState,
  TyllerGhosttySearchStatus, TyllerGhosttySearchViewportSpan,
  TyllerGhosttySelection, TyllerGhosttyTerminalOptions,
  TyllerGhosttyTerminalResourceStats, TyllerGhosttyWasmExports,
} from "./types";
import type { TyllerGhosttyInstance } from "./TyllerGhostty";
import type { GpuGlyphBatch } from "./gpuGlyphs";
import type { GhosttyTerminalEvent } from "../types";
import { type RecordViewHolder, alignCapacity, checkResult, clampInteger, normalizeLimit, validateDimensions } from "./wasmDecoders";
import {
  type RenderStateContext, type RenderViewCache, clearRenderViewCache,
  createRenderViewCache, readBufferLines, readGpuGlyphTable, readGpuRenderState,
  readGraphemeAt, readHyperlinkAt, readPendingGpuGlyphs, readRenderState,
} from "./terminalRenderState";
import {
  type TerminalOpsContext, drainTerminalEvents, drainTerminalOutputBytes,
  encodeTerminalKey, readSearchStatus, readSearchViewportMatches,
  readTerminalSelection, readTerminalSelectionText, readTerminalTextRange,
  setTerminalPalette, setTerminalSearchQuery, setTerminalSelection, writeTerminalBytes,
} from "./terminalOps";

const DEFAULT_SCROLLBACK_BYTES = 8 * 1024 * 1024;
const MAX_SCROLLBACK_BYTES = 64 * 1024 * 1024;
const DEFAULT_SCROLLBACK_LINES = 10_000;
const MAX_SCROLLBACK_LINES = 100_000;
const INPUT_CAPACITY_ALIGNMENT = 4 * 1024;

export class TyllerGhosttyTerminal {
  private readonly cache: RenderViewCache = createRenderViewCache();
  private readonly recordView: RecordViewHolder = { view: null };
  private readonly handle: number;
  private exports: TyllerGhosttyWasmExports;
  private memory: WebAssembly.Memory;
  private instance: TyllerGhosttyInstance;
  private readonly ownsInstance: boolean;
  private inputPointer = 0;
  private inputCapacity = 0;
  private readonly textEncoder = new TextEncoder();
  private format: TyllerGhosttyRenderFormat = "soa";
  private disposed = false;

  constructor(
    instance: TyllerGhosttyInstance,
    cols: number,
    rows: number,
    options: TyllerGhosttyTerminalOptions,
    ownsInstance: boolean,
  ) {
    validateDimensions(cols, rows);
    const maxScrollbackBytes = normalizeLimit(options.maxScrollbackBytes, DEFAULT_SCROLLBACK_BYTES, MAX_SCROLLBACK_BYTES);
    const maxScrollbackLines = normalizeLimit(options.maxScrollbackLines, DEFAULT_SCROLLBACK_LINES, MAX_SCROLLBACK_LINES);
    this.instance = instance;
    this.ownsInstance = ownsInstance;
    this.exports = instance.exports;
    this.memory = this.exports.memory;
    this.handle = this.exports.restty_create_with_limits(cols, rows, maxScrollbackBytes, maxScrollbackLines);
    if (!this.handle) throw new Error("Failed to create adapted Ghostty terminal");
    instance.register(this);
  }

  get cols(): number {
    this.assertLive();
    return this.exports.restty_cols(this.handle);
  }

  get rows(): number {
    this.assertLive();
    return this.exports.restty_rows(this.handle);
  }

  write(bytes: Uint8Array): void {
    this.assertLive();
    writeTerminalBytes(this.opsContext(), bytes);
  }

  resize(cols: number, rows: number): void {
    this.assertLive();
    validateDimensions(cols, rows);
    checkResult(this.exports.restty_resize(this.handle, cols, rows), "resize");
  }

  setPixelSize(widthPx: number, heightPx: number): void {
    this.assertLive();
    checkResult(this.exports.restty_set_pixel_size(this.handle, clampInteger(widthPx, 0, 0xffff_ffff), clampInteger(heightPx, 0, 0xffff_ffff)), "set pixel size");
  }

  /**
   * The linear memory this terminal lives in. `memory.buffer` is replaced (and
   * the old buffer detached) whenever the memory grows; read it again after any
   * call that can allocate. Do not retain it past `dispose()`.
   */
  get wasmMemory(): WebAssembly.Memory {
    this.assertLive();
    return this.memory;
  }

  /** Linear memory of the instance this terminal lives in, in bytes. */
  get instanceMemoryBytes(): number {
    this.assertLive();
    return this.memory.buffer.byteLength;
  }

  /**
   * Bytes of page memory the primary screen holds (scrollback plus the active
   * area). A byte limit below this prunes history; at or above it does not.
   */
  scrollbackPageBytes(): number {
    this.assertLive();
    return this.exports.restty_scrollback_page_bytes(this.handle);
  }

  /**
   * Changes the primary-screen scrollback limits. Lowering prunes complete
   * historical pages immediately; raising only permits growth.
   */
  setScrollbackLimits(maxBytes: number, maxLines: number): void {
    this.assertLive();
    checkResult(this.exports.restty_set_scrollback_limits(this.handle, clampInteger(maxBytes, 1, MAX_SCROLLBACK_BYTES), clampInteger(maxLines, 1, MAX_SCROLLBACK_LINES)), "set scrollback limits");
  }

  /** The cell format written by the next update. New terminals use `"soa"`. */
  get renderFormat(): TyllerGhosttyRenderFormat {
    return this.format;
  }

  /**
   * Selects the per-cell format. Switching releases the previous format's
   * buffers, invalidates every borrowed view and forces full damage on the
   * next update (and a new glyph epoch when leaving the GPU format).
   */
  setRenderFormat(format: TyllerGhosttyRenderFormat): void {
    this.assertLive();
    if (format === this.format) return;
    checkResult(this.exports.restty_set_render_format(this.handle, format === "gpu" ? 1 : 0), "set render format");
    this.format = format;
  }

  updateRenderState(): TyllerGhosttyRenderState {
    this.assertLive();
    this.assertFormat("soa", "updateRenderState");
    checkResult(this.exports.restty_render_update(this.handle), "update render state");
    return readRenderState(this.renderContext());
  }

  /**
   * Updates the render state in the GPU format: one 16-byte record per cell
   * (see `gpuCells.ts`), exact per-row dirtiness and interned glyph ids. The
   * terminal must be in the `"gpu"` format (`setRenderFormat`).
   */
  updateGpuRenderState(): TyllerGhosttyGpuRenderState {
    this.assertLive();
    this.assertFormat("gpu", "updateGpuRenderState");
    checkResult(this.exports.restty_render_update(this.handle), "update GPU render state");
    return readGpuRenderState(this.renderContext());
  }

  /**
   * Glyphs interned since the last `acknowledgeGpuGlyphs()`, read now (the
   * `newGlyphs` of an earlier state is a snapshot taken at its update).
   * Borrowed; valid until the next call that can allocate.
   */
  pendingGpuGlyphs(): GpuGlyphBatch {
    this.assertLive();
    return readPendingGpuGlyphs(this.renderContext());
  }

  /** Marks every glyph delivered by `newGlyphs` so far as consumed. */
  acknowledgeGpuGlyphs(): void {
    this.assertLive();
    this.exports.restty_gpu_glyphs_ack(this.handle);
  }

  /**
   * The complete glyph table of the current epoch, for rebuilding an id map
   * (for example after a renderer is attached to an already-running terminal).
   * Borrowed; valid until the next call that can allocate.
   */
  gpuGlyphTable(): GpuGlyphBatch {
    this.assertLive();
    return readGpuGlyphTable(this.renderContext());
  }

  /**
   * Reads buffer lines `firstLine..lastLine` (absolute, scrollback included)
   * straight from the screen: the viewport and the render state are left
   * untouched, in either render format. Lines past the end are omitted.
   */
  readLines(firstLine: number, lastLine: number): TyllerGhosttyLine[] {
    this.assertLive();
    if (!Number.isSafeInteger(firstLine) || !Number.isSafeInteger(lastLine) || firstLine < 0 || lastLine < firstLine) return [];
    return readBufferLines(this.renderContext(), this.cols, this.scrollbar().total, firstLine, lastLine);
  }

  releaseRenderState(): void {
    this.assertLive();
    this.exports.restty_render_release(this.handle);
  }

  compactRenderState(): void {
    this.assertLive();
    checkResult(this.exports.restty_render_compact(this.handle), "compact render state");
  }

  resourceStats(): TyllerGhosttyTerminalResourceStats {
    this.assertLive();
    return {
      cellCapacity: this.exports.restty_cell_capacity(this.handle),
      rowCapacity: this.exports.restty_row_capacity(this.handle),
      renderStateResets: this.exports.restty_render_reset_count(this.handle),
      renderFormat: this.format,
      glyphCount: this.exports.restty_gpu_glyph_count(this.handle),
      glyphEpoch: this.exports.restty_gpu_epoch(this.handle),
    };
  }

  drainOutputBytes(): Uint8Array {
    this.assertLive();
    return drainTerminalOutputBytes(this.opsContext());
  }

  drainEvents(): GhosttyTerminalEvent[] {
    this.assertLive();
    return drainTerminalEvents(this.opsContext());
  }

  enableSemanticMarkers(enabled: boolean): void {
    this.assertLive();
    this.exports.restty_semantic_markers_enable(this.handle, Number(enabled));
  }

  semanticMarkerLine(id: number): number | null {
    this.assertLive();
    if (!Number.isInteger(id) || id <= 0 || id > 0xffff_ffff) return null;
    const line = this.exports.restty_semantic_marker_line(this.handle, id);
    return line < 0 ? null : line;
  }

  bufferCursorLine(): number {
    this.assertLive();
    const bar = this.scrollbar();
    return bar.total - bar.length + this.exports.restty_active_cursor_y(this.handle);
  }

  bufferCursorColumn(): number {
    this.assertLive();
    return this.exports.restty_active_cursor_x(this.handle);
  }

  semanticMarkerColumn(id: number): number | null {
    this.assertLive();
    if (!Number.isInteger(id) || id <= 0 || id > 0xffff_ffff) return null;
    const column = this.exports.restty_semantic_marker_column(this.handle, id);
    return column < 0 ? null : column;
  }

  semanticMarkerCount(): number {
    this.assertLive();
    return this.exports.restty_semantic_marker_count(this.handle);
  }

  readTextRange(startLine: number, endLine: number, startCol = 0, endCol = this.cols - 1): string {
    this.assertLive();
    return readTerminalTextRange(this.opsContext(), this.scrollbar().total, this.cols, startLine, endLine, startCol, endCol);
  }

  scrollViewport(deltaRows: number): void {
    this.assertLive();
    checkResult(this.exports.restty_scroll_viewport(this.handle, clampInteger(deltaRows, -0x7fff_ffff, 0x7fff_ffff)), "scroll viewport");
  }

  scrollViewportTo(row: number): void {
    this.assertLive();
    checkResult(this.exports.restty_scroll_viewport_to(this.handle, clampInteger(row, 0, 0xffff_ffff)), "scroll viewport to row");
  }

  mode(value: number, ansi = false): boolean {
    this.assertLive();
    return this.exports.restty_mode(this.handle, clampInteger(value, 0, 0xffff), ansi ? 1 : 0) !== 0;
  }

  modes(): {
    readonly alternateScreen: boolean;
    readonly bracketedPaste: boolean;
    readonly focusReporting: boolean;
    readonly mouseTracking: boolean;
    readonly synchronizedOutput: boolean;
  } {
    const bits = this.modeBits();
    return {
      alternateScreen: (bits & (1 << 0)) !== 0,
      bracketedPaste: (bits & (1 << 1)) !== 0,
      focusReporting: (bits & (1 << 2)) !== 0,
      mouseTracking: (bits & (1 << 3)) !== 0,
      synchronizedOutput: (bits & (1 << 4)) !== 0,
    };
  }

  modeBits(): number {
    this.assertLive();
    return this.exports.restty_mode_bits(this.handle);
  }

  /** Active Kitty keyboard protocol flags on the active screen. */
  kittyKeyboardFlags(): number {
    this.assertLive();
    return this.exports.restty_kitty_keyboard_flags(this.handle);
  }

  setCursorOptions(style: "block" | "underline" | "bar", blinking: boolean): void {
    this.assertLive();
    checkResult(this.exports.restty_set_cursor_options(this.handle, style === "block" ? 0 : style === "underline" ? 1 : 2, blinking ? 1 : 0), "set cursor options");
  }

  encodeKey(event: TyllerGhosttyKeyEvent): Uint8Array {
    this.assertLive();
    return encodeTerminalKey(this.opsContext(), event);
  }

  setSearchQuery(query: string): TyllerGhosttySearchStatus {
    this.assertLive();
    return setTerminalSearchQuery(this.opsContext(), query, () => this.clearSearch());
  }

  clearSearch(): void {
    this.assertLive();
    checkResult(this.exports.restty_search_clear(this.handle), "clear search");
  }

  stepSearch(budget = 256): TyllerGhosttySearchStatus {
    this.assertLive();
    checkResult(this.exports.restty_search_step(this.handle, clampInteger(budget, 1, 4_096)), "step search");
    return this.searchStatus();
  }

  selectSearchMatch(direction: "next" | "previous"): TyllerGhosttySearchStatus {
    this.assertLive();
    const result = direction === "next" ? this.exports.restty_search_select_next(this.handle) : this.exports.restty_search_select_prev(this.handle);
    checkResult(result, `select ${direction} search match`);
    return this.searchStatus();
  }

  searchStatus(): TyllerGhosttySearchStatus {
    this.assertLive();
    return readSearchStatus(this.opsContext());
  }

  searchViewportMatches(): TyllerGhosttySearchViewportSpan[] {
    this.assertLive();
    return readSearchViewportMatches(this.opsContext());
  }

  scrollbar(): { readonly total: number; readonly offset: number; readonly length: number } {
    this.assertLive();
    return {
      total: this.exports.restty_scrollbar_total(this.handle),
      offset: this.exports.restty_scrollbar_offset(this.handle),
      length: this.exports.restty_scrollbar_len(this.handle),
    };
  }

  setSelection(selection: TyllerGhosttySelection | null): void {
    this.assertLive();
    setTerminalSelection(this.opsContext(), selection);
  }

  selection(): TyllerGhosttySelection | null {
    this.assertLive();
    return readTerminalSelection(this.opsContext());
  }

  selectionText(): string {
    this.assertLive();
    return readTerminalSelectionText(this.opsContext());
  }

  setDefaultColors(foreground: number, background: number, cursor: number): void {
    this.assertLive();
    checkResult(this.exports.restty_set_default_colors(this.handle, foreground >>> 0, background >>> 0, cursor >>> 0), "set default colors");
  }

  setPalette(colors: Uint8Array): void {
    this.assertLive();
    setTerminalPalette(this.opsContext(), colors);
  }

  resetPalette(): void {
    this.assertLive();
    checkResult(this.exports.restty_reset_palette(this.handle), "reset palette");
  }

  graphemeAt(state: TyllerGhosttyRenderState, cellIndex: number): string {
    return readGraphemeAt(state, cellIndex);
  }

  hyperlinkAt(state: TyllerGhosttyRenderBase, cellIndex: number): string | null {
    return readHyperlinkAt(state, cellIndex);
  }

  /**
   * Re-reads the GPU render state of the last update without updating. Use it
   * to refresh borrowed views after another terminal grew the shared WASM
   * memory (which detaches every earlier `ArrayBuffer`).
   */
  readGpuRenderState(): TyllerGhosttyGpuRenderState {
    this.assertLive();
    this.assertFormat("gpu", "readGpuRenderState");
    return readGpuRenderState(this.renderContext());
  }

  /**
   * Destroys the terminal. A terminal that owns its instance drops the whole
   * linear memory without running WASM teardown; one on a shared instance frees
   * its allocations back to that instance's allocator.
   */
  dispose(): void {
    if (this.disposed) return;
    const instance = this.instance;
    try {
      if (!this.ownsInstance) {
        if (this.inputPointer) this.exports.restty_free(this.inputPointer, this.inputCapacity);
        this.exports.restty_destroy(this.handle);
      }
    } finally {
      this.invalidate();
      instance.forget(this);
      if (this.ownsInstance) instance.dispose();
    }
  }

  /** @internal Drops every reference into the instance without calling WASM. */
  invalidate(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.inputPointer = 0;
    this.inputCapacity = 0;
    clearRenderViewCache(this.cache);
    this.recordView.view = null;
    this.exports = null as never;
    this.memory = null as never;
    this.instance = null as never;
  }

  private renderContext(): RenderStateContext {
    return { exports: this.exports, handle: this.handle, memory: this.memory, cache: this.cache, recordView: this.recordView };
  }

  private opsContext(): TerminalOpsContext {
    return {
      exports: this.exports, handle: this.handle, memory: this.memory, recordView: this.recordView,
      textEncoder: this.textEncoder, writeInput: (bytes) => this.writeInput(bytes), allocate: (length) => this.allocate(length),
    };
  }

  private writeInput(bytes: Uint8Array): number {
    this.ensureInputCapacity(bytes.byteLength);
    new Uint8Array(this.memory.buffer, this.inputPointer, bytes.byteLength).set(bytes);
    return this.inputPointer;
  }

  private assertFormat(expected: TyllerGhosttyRenderFormat, operation: string): void {
    if (this.format !== expected) {
      throw new Error(`Adapted Ghostty ${operation} requires the "${expected}" render format (current: "${this.format}")`);
    }
  }

  private allocate(length: number): number {
    const pointer = this.exports.restty_alloc(length);
    if (!pointer) throw new Error("Adapted Ghostty WASM allocation failed");
    return pointer;
  }

  private ensureInputCapacity(length: number): void {
    if (length <= this.inputCapacity) return;
    if (this.inputPointer) this.exports.restty_free(this.inputPointer, this.inputCapacity);
    this.inputPointer = 0;
    this.inputCapacity = 0;
    const capacity = Math.max(INPUT_CAPACITY_ALIGNMENT, alignCapacity(Math.ceil(length * 1.125), INPUT_CAPACITY_ALIGNMENT));
    this.inputPointer = this.allocate(capacity);
    this.inputCapacity = capacity;
  }

  private assertLive(): void {
    if (this.disposed) throw new Error("Adapted Ghostty terminal has been disposed");
  }
}
