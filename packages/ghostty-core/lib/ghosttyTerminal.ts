import {
  DirtyState,
  type GhosttyCell,
  type GhosttyTerminalConfig,
  type GhosttyTerminalEvent,
  type GhosttyWasmExports,
  type PackedViewport,
  type RenderStateColors,
  type RenderStateCursor,
  type TerminalHandle,
} from './types';
import {
  TerminalEventDecoder,
  decodeCursorStyle,
  encodeCursorStyle,
  nextPowerOfTwo,
  terminalTextDecoder,
} from './terminalEventDecoder';
import {
  GHOSTTY_CELL_SIZE,
  type HyperlinkBufferState,
  initGhosttyCellPool,
  parseCellsIntoGhosttyPool,
  parsePackedGhosttyCells,
  readGhosttyHyperlinkUri,
  writeTerminalConfig,
} from './ghosttyTerminalHelpers';

/**
 * GhosttyTerminal - High-performance terminal emulator
 *
 * Uses Ghostty's native RenderState for optimal performance:
 * - ONE call to update all state (renderStateUpdate)
 * - ONE call to get all cells (getViewport)
 * - No per-row WASM boundary crossings!
 */
export class GhosttyTerminal {
  private exports: GhosttyWasmExports;
  private memory: WebAssembly.Memory;
  private handle: TerminalHandle;
  private _cols: number;
  private _rows: number;
  private inputBufferPtr: number = 0;
  private inputBufferSize: number = 0;
  private responseBufferPtr: number = 0;
  private readonly responseBufferSize: number = 256;
  private eventBufferPtr: number = 0;
  private readonly eventBufferSize: number = 64 * 1024;
  private readonly eventDecoder = new TerminalEventDecoder();
  private readonly hyperlinkBuffer: HyperlinkBufferState = { ptr: 0, size: 0 };
  private disposed = false;

  /** Reusable buffer for viewport operations */
  private viewportBufferPtr: number = 0;
  private viewportBufferSize: number = 0;

  /** Cell pool for zero-allocation rendering */
  private cellPool: GhosttyCell[] = [];

  /** Small buffer for grapheme lookups (reused to avoid allocation) */
  private graphemeBuffer: Uint32Array | null = null;
  private graphemeBufferPtr: number = 0;

  constructor(
    exports: GhosttyWasmExports,
    memory: WebAssembly.Memory,
    cols: number = 80,
    rows: number = 24,
    config?: GhosttyTerminalConfig
  ) {
    this.exports = exports;
    this.memory = memory;
    this._cols = cols;
    this._rows = rows;
    this.handle = config
      ? writeTerminalConfig(this.exports, this.memory, cols, rows, config)
      : this.exports.ghostty_terminal_new(cols, rows);
    if (!this.handle) throw new Error('Failed to create terminal');
    this.ensureGraphemeBuffer();
    this.initCellPool();
  }

  get cols(): number { return this._cols; }
  get rows(): number { return this._rows; }

  // Lifecycle
  write(data: string | Uint8Array): void {
    this.assertLive();
    const bytes = typeof data === 'string' ? new TextEncoder().encode(data) : data;
    if (bytes.length === 0) return;
    if (bytes.length > this.inputBufferSize) {
      if (this.inputBufferPtr) this.exports.ghostty_wasm_free_u8_array(this.inputBufferPtr, this.inputBufferSize);
      this.inputBufferPtr = 0;
      this.inputBufferSize = 0;
      const size = nextPowerOfTwo(bytes.length);
      this.inputBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(size);
      if (!this.inputBufferPtr) throw new Error('Failed to allocate terminal input buffer');
      this.inputBufferSize = size;
    }
    new Uint8Array(this.memory.buffer, this.inputBufferPtr, bytes.length).set(bytes);
    this.exports.ghostty_terminal_write(this.handle, this.inputBufferPtr, bytes.length);
  }

  resize(cols: number, rows: number): void {
    this.assertLive();
    if (cols === this._cols && rows === this._rows) return;
    this._cols = cols;
    this._rows = rows;
    this.exports.ghostty_terminal_resize(this.handle, cols, rows);
    this.invalidateBuffers();
    this.ensureGraphemeBuffer();
    this.initCellPool();
  }

  free(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.inputBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.inputBufferPtr, this.inputBufferSize);
      this.inputBufferPtr = 0;
      this.inputBufferSize = 0;
    }
    if (this.viewportBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.viewportBufferPtr, this.viewportBufferSize);
      this.viewportBufferPtr = 0;
    }
    if (this.responseBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.responseBufferPtr, this.responseBufferSize);
      this.responseBufferPtr = 0;
    }
    if (this.eventBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.eventBufferPtr, this.eventBufferSize);
      this.eventBufferPtr = 0;
    }
    if (this.hyperlinkBuffer.ptr) {
      this.exports.ghostty_wasm_free_u8_array(this.hyperlinkBuffer.ptr, this.hyperlinkBuffer.size);
      this.hyperlinkBuffer.ptr = 0;
      this.hyperlinkBuffer.size = 0;
    }
    if (this.graphemeBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.graphemeBufferPtr, 16 * 4);
      this.graphemeBufferPtr = 0;
      this.graphemeBuffer = null;
    }
    this.viewportBufferSize = 0;
    this.cellPool.length = 0;
    this.exports.ghostty_terminal_free(this.handle);
  }

  // RenderState API
  update(): DirtyState {
    this.assertLive();
    return this.exports.ghostty_render_state_update(this.handle) as DirtyState;
  }

  getCursor(): RenderStateCursor {
    this.update();
    return this.getCursorSnapshot();
  }

  getCursorSnapshot(): RenderStateCursor {
    this.assertLive();
    return {
      x: this.exports.ghostty_render_state_get_cursor_x(this.handle),
      y: this.exports.ghostty_render_state_get_cursor_y(this.handle),
      viewportX: this.exports.ghostty_render_state_get_cursor_x(this.handle),
      viewportY: this.exports.ghostty_render_state_get_cursor_y(this.handle),
      visible: !!this.exports.ghostty_render_state_get_cursor_visible(this.handle),
      blinking: !!this.exports.ghostty_render_state_get_cursor_blinking(this.handle),
      style: decodeCursorStyle(this.exports.ghostty_render_state_get_cursor_style(this.handle)),
    };
  }

  getColors(): RenderStateColors {
    this.assertLive();
    const bg = this.exports.ghostty_render_state_get_bg_color(this.handle);
    const fg = this.exports.ghostty_render_state_get_fg_color(this.handle);
    return {
      background: { r: (bg >> 16) & 0xff, g: (bg >> 8) & 0xff, b: bg & 0xff },
      foreground: { r: (fg >> 16) & 0xff, g: (fg >> 8) & 0xff, b: fg & 0xff },
      cursor: null, // TODO: Add cursor color support
    };
  }

  isRowDirty(y: number): boolean {
    this.assertLive();
    return this.exports.ghostty_render_state_is_row_dirty(this.handle, y);
  }

  markClean(): void {
    this.assertLive();
    this.exports.ghostty_render_state_mark_clean(this.handle);
  }

  getViewport(): GhosttyCell[] {
    const packed = this.getPackedViewport();
    parseCellsIntoGhosttyPool(this.memory, this.cellPool, packed.bytes.byteOffset, packed.cellCount);
    return this.cellPool;
  }

  getPackedViewport(): PackedViewport {
    this.assertLive();
    const totalCells = this._cols * this._rows;
    const neededSize = totalCells * GHOSTTY_CELL_SIZE;
    this.ensureViewportBuffer(neededSize);
    const count = this.exports.ghostty_render_state_get_viewport(this.handle, this.viewportBufferPtr, totalCells);
    if (count < 0) throw new Error('Failed to read packed terminal viewport');
    return {
      bytes: new Uint8Array(this.memory.buffer, this.viewportBufferPtr, count * GHOSTTY_CELL_SIZE),
      cellCount: count,
      cellStride: GHOSTTY_CELL_SIZE,
      cols: this._cols,
      rows: this._rows,
    };
  }

  // Compatibility methods
  getLine(y: number): GhosttyCell[] | null {
    if (y < 0 || y >= this._rows) return null;
    this.update();
    return this.getLineSnapshot(y);
  }

  getLineSnapshot(y: number): GhosttyCell[] | null {
    if (y < 0 || y >= this._rows) return null;
    const viewport = this.getViewport();
    const start = y * this._cols;
    return viewport.slice(start, start + this._cols).map((cell) => ({ ...cell }));
  }

  isDirty(): boolean { return this.update() !== DirtyState.NONE; }
  needsFullRedraw(): boolean { return this.update() === DirtyState.FULL; }
  clearDirty(): void { this.markClean(); }

  // Terminal modes
  isAlternateScreen(): boolean {
    this.assertLive();
    return !!this.exports.ghostty_terminal_is_alternate_screen(this.handle);
  }
  hasBracketedPaste(): boolean { return this.getMode(2004, false); }
  hasFocusEvents(): boolean { return this.getMode(1004, false); }
  hasMouseTracking(): boolean {
    this.assertLive();
    return this.exports.ghostty_terminal_has_mouse_tracking(this.handle) !== 0;
  }

  // Extended API
  getDimensions(): { cols: number; rows: number } { return { cols: this._cols, rows: this._rows }; }
  getScrollbackLength(): number {
    this.assertLive();
    return this.exports.ghostty_terminal_get_scrollback_length(this.handle);
  }

  getPackedScrollbackLine(offset: number): PackedViewport | null {
    this.update();
    return this.getPackedScrollbackLineSnapshot(offset);
  }

  getPackedScrollbackLineSnapshot(offset: number): PackedViewport | null {
    this.assertLive();
    this.ensureViewportBuffer(this._cols * GHOSTTY_CELL_SIZE);
    const count = this.exports.ghostty_terminal_get_scrollback_line(this.handle, offset, this.viewportBufferPtr, this._cols);
    if (count < 0) return null;
    return {
      bytes: new Uint8Array(this.memory.buffer, this.viewportBufferPtr, count * GHOSTTY_CELL_SIZE),
      cellCount: count,
      cellStride: GHOSTTY_CELL_SIZE,
      cols: this._cols,
      rows: 1,
    };
  }

  getScrollbackLine(offset: number): GhosttyCell[] | null {
    this.update();
    return this.getScrollbackLineSnapshot(offset);
  }

  getScrollbackLineSnapshot(offset: number): GhosttyCell[] | null {
    const packed = this.getPackedScrollbackLineSnapshot(offset);
    if (!packed) return null;
    return parsePackedGhosttyCells(this.memory.buffer, packed.bytes, packed.cellCount);
  }

  isRowWrapped(row: number): boolean {
    this.assertLive();
    return this.exports.ghostty_terminal_is_row_wrapped(this.handle, row) !== 0;
  }

  isScrollbackRowWrapped(offset: number): boolean {
    this.assertLive();
    return this.exports.ghostty_terminal_is_scrollback_row_wrapped(this.handle, offset) !== 0;
  }

  getHyperlinkUri(row: number, col: number): string | null {
    this.assertLive();
    if (!this.exports.ghostty_terminal_get_hyperlink_uri) return null;
    return readGhosttyHyperlinkUri(this.exports, this.memory, this.handle, this.hyperlinkBuffer, false, row, col);
  }

  getScrollbackHyperlinkUri(offset: number, col: number): string | null {
    this.assertLive();
    if (!this.exports.ghostty_terminal_get_scrollback_hyperlink_uri) return null;
    return readGhosttyHyperlinkUri(this.exports, this.memory, this.handle, this.hyperlinkBuffer, true, offset, col);
  }

  hasResponse(): boolean {
    this.assertLive();
    return this.exports.ghostty_terminal_has_response(this.handle);
  }

  readResponse(): string | null {
    const bytes = this.readResponseBytes();
    return bytes ? terminalTextDecoder.decode(bytes) : null;
  }

  readResponseBytes(): Uint8Array | null {
    this.assertLive();
    if (!this.hasResponse()) return null;
    if (!this.responseBufferPtr) {
      this.responseBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(this.responseBufferSize);
      if (!this.responseBufferPtr) throw new Error('Failed to allocate terminal response buffer');
    }
    const bytesRead = this.exports.ghostty_terminal_read_response(this.handle, this.responseBufferPtr, this.responseBufferSize);
    if (bytesRead <= 0) return null;
    return new Uint8Array(this.memory.buffer, this.responseBufferPtr, bytesRead).slice();
  }

  drainEvents(): GhosttyTerminalEvent[] {
    this.assertLive();
    const events: GhosttyTerminalEvent[] = [];
    if (!this.exports.ghostty_terminal_has_events) return events;
    if (!this.eventBufferPtr) {
      this.eventBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(this.eventBufferSize);
      if (!this.eventBufferPtr) throw new Error('Failed to allocate terminal event buffer');
    }
    while (this.exports.ghostty_terminal_has_events(this.handle)) {
      const bytesRead = this.exports.ghostty_terminal_read_events(this.handle, this.eventBufferPtr, this.eventBufferSize);
      if (bytesRead <= 0) break;
      this.eventDecoder.push(new Uint8Array(this.memory.buffer, this.eventBufferPtr, bytesRead), events);
    }
    const dropped = this.exports.ghostty_terminal_take_dropped_events(this.handle);
    if (dropped > 0) events.push({ type: 'overflow', dropped });
    return events;
  }

  getMode(mode: number, isAnsi: boolean = false): boolean {
    this.assertLive();
    return this.exports.ghostty_terminal_get_mode(this.handle, mode, isAnsi) !== 0;
  }

  setCursorOptions(style: 'block' | 'underline' | 'bar', blinking: boolean): void {
    this.assertLive();
    this.exports.ghostty_terminal_set_cursor_style(this.handle, encodeCursorStyle(style));
    this.exports.ghostty_terminal_set_cursor_blinking(this.handle, blinking);
  }

  getGrapheme(row: number, col: number): number[] | null {
    this.assertLive();
    this.ensureGraphemeBuffer();
    const count = this.exports.ghostty_render_state_get_grapheme(this.handle, row, col, this.graphemeBufferPtr, 16);
    if (count < 0) return null;
    return Array.from(new Uint32Array(this.memory.buffer, this.graphemeBufferPtr, count));
  }

  getGraphemeString(row: number, col: number): string {
    const codepoints = this.getGrapheme(row, col);
    if (!codepoints || codepoints.length === 0) return ' ';
    return String.fromCodePoint(...codepoints);
  }

  getScrollbackGrapheme(offset: number, col: number): number[] | null {
    this.assertLive();
    this.ensureGraphemeBuffer();
    const count = this.exports.ghostty_terminal_get_scrollback_grapheme(this.handle, offset, col, this.graphemeBufferPtr, 16);
    if (count < 0) return null;
    return Array.from(new Uint32Array(this.memory.buffer, this.graphemeBufferPtr, count));
  }

  getScrollbackGraphemeString(offset: number, col: number): string {
    const codepoints = this.getScrollbackGrapheme(offset, col);
    if (!codepoints || codepoints.length === 0) return ' ';
    return String.fromCodePoint(...codepoints);
  }

  // Private helpers
  private assertLive(): void {
    if (this.disposed) throw new Error('Terminal has been freed');
  }

  private initCellPool(): void {
    initGhosttyCellPool(this.cellPool, this._cols * this._rows);
  }

  private ensureViewportBuffer(neededSize: number): void {
    if (!this.viewportBufferPtr || this.viewportBufferSize < neededSize) {
      if (this.viewportBufferPtr) this.exports.ghostty_wasm_free_u8_array(this.viewportBufferPtr, this.viewportBufferSize);
      this.viewportBufferPtr = 0;
      this.viewportBufferSize = 0;
      this.viewportBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(neededSize);
      if (!this.viewportBufferPtr) throw new Error('Failed to allocate terminal viewport buffer');
      this.viewportBufferSize = neededSize;
    }
  }

  private ensureGraphemeBuffer(): void {
    if (!this.graphemeBufferPtr) {
      this.graphemeBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(16 * 4);
      if (!this.graphemeBufferPtr) throw new Error('Failed to allocate grapheme buffer');
    }
    if (!this.graphemeBuffer || this.graphemeBuffer.buffer !== this.memory.buffer) {
      this.graphemeBuffer = new Uint32Array(this.memory.buffer, this.graphemeBufferPtr, 16);
    }
  }

  private invalidateBuffers(): void {
    if (this.viewportBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.viewportBufferPtr, this.viewportBufferSize);
      this.viewportBufferPtr = 0;
      this.viewportBufferSize = 0;
    }
    if (this.graphemeBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(this.graphemeBufferPtr, 16 * 4);
      this.graphemeBufferPtr = 0;
    }
    this.graphemeBuffer = null;
  }
}
