import type { ViewportLinkSource } from "@/features/terminal/ghostty/core/ViewportLinkResolver";
import type {
  PackedTerminalViewport, TerminalCursor, TerminalDamage, TerminalModelDiagnostics, TerminalModes,
} from "@/features/terminal/backend/contracts";
import type { TyllerGhostty, TyllerGhosttyTerminal } from "@tyller/ghostty-core/adapted";
import type { GhosttyTerminalEvent, KeyEvent } from "@tyller/ghostty-core/protocol";
import { PromptPresentationGate } from "./core/PromptPresentationGate";
import { ResizePromptHold } from "./core/ResizePromptHold";
import type { TerminalCellReader } from "./core/packedCells";
import { SynchronizedOutputPresentationGate } from "./core/SynchronizedOutputPresentationGate";
import { MIN_SCROLLBACK_BYTES, normalizeScrollbackLines, requestedScrollbackBytes } from "./core/scrollbackBudget";
import { clearTerminalBufferSequence } from "./core/terminalActions";
import type {
  GhosttyGpuFrame, GhosttyGpuFrameOptions, GhosttyRenderFormat, GhosttySearchStatus,
  GhosttySearchViewportSpan, GhosttyTerminalModelApi, GhosttyTerminalModelOptions,
  TerminalBufferPoint, TerminalBufferSelection,
} from "./GhosttyTerminalModel";
import { AdaptedModelBuffers } from "./adaptedModelBuffers";
import {
  type BufferLine, DEFAULT_MODES, FULL_DAMAGE, type ScrollPosition,
  applyTerminalConfig, clampInteger, computeWordRange, emptyBufferLine,
  encodePalette, formatSelectionText, mergeDamage, modesFromBits,
  scrollPositionFromScrollbar, selectionDamage, validateDimensions,
} from "./adaptedModelHelpers";

type AdaptedGhosttyTerminalModelOptions = GhosttyTerminalModelOptions & {
  /** Initial scrollback byte limit when the global budget grants less than requested. */
  readonly scrollbackByteLimit?: number;
};

export class AdaptedGhosttyTerminalModel implements GhosttyTerminalModelApi {
  readonly backend: GhosttyTerminalModelOptions["backend"];
  readonly requestedScrollbackBytes: number;
  readonly #terminal: TyllerGhosttyTerminal;
  readonly #buffers: AdaptedModelBuffers;
  #blockMatch: { line: number; col: number; len: number } | null = null;
  readonly #damageListeners = new Set<() => void>();
  #replySink: ((bytes: Uint8Array) => void) | null;
  #eventSink: ((event: GhosttyTerminalEvent) => void) | null;
  #onDispose: (() => void) | null;
  #contentRevision = 0;
  #searchRevision = -1;
  #writeCount = 0;
  #writeDepth = 0;
  #damageNotificationPending = false;
  #modeBitsValue = 0;
  #modesValue = DEFAULT_MODES;
  #scrollPositionValue: ScrollPosition | null = null;
  readonly #promptPresentation: PromptPresentationGate;
  readonly #resizePromptHold: ResizePromptHold;
  readonly #synchronizedOutputPresentation: SynchronizedOutputPresentationGate;
  #colsValue: number;
  #rowsValue: number;
  #scrollbackLines: number;
  #scrollbackBytesLimit: number;
  #disposed = false;

  constructor(ghostty: TyllerGhostty, options: AdaptedGhosttyTerminalModelOptions) {
    validateDimensions(options.cols, options.rows);
    this.backend = options.backend;
    this.#colsValue = options.cols;
    this.#rowsValue = options.rows;
    this.#replySink = options.onReply ?? null;
    this.#eventSink = options.onEvent ?? null;
    this.#onDispose = options.onDispose ?? null;
    this.#scrollbackLines = normalizeScrollbackLines(options.config?.scrollbackLimit);
    this.requestedScrollbackBytes = requestedScrollbackBytes(this.#scrollbackLines, options.cols);
    this.#scrollbackBytesLimit = clampInteger(options.scrollbackByteLimit ?? this.requestedScrollbackBytes, MIN_SCROLLBACK_BYTES, this.requestedScrollbackBytes);
    this.#terminal = ghostty.createTerminal(options.cols, options.rows, {
      maxScrollbackLines: this.#scrollbackLines,
      maxScrollbackBytes: this.#scrollbackBytesLimit,
    });
    this.#buffers = new AdaptedModelBuffers(this.#terminal);
    const notify = () => this.#notifyDamage();
    this.#promptPresentation = new PromptPresentationGate(notify);
    this.#resizePromptHold = new ResizePromptHold(notify);
    this.#synchronizedOutputPresentation = new SynchronizedOutputPresentationGate(notify);
    try { applyTerminalConfig(this.#terminal, options.config); }
    catch (error) { this.#terminal.dispose(); throw error; }
  }

  isDisposed(): boolean { return this.#disposed; }
  get scrollbackByteLimit(): number { return this.#scrollbackBytesLimit; }
  scrollbackPageBytes(): number { this.#assertLive(); return this.#terminal.scrollbackPageBytes(); }

  setScrollbackByteLimit(bytes: number): void {
    this.#assertLive();
    const next = clampInteger(bytes, MIN_SCROLLBACK_BYTES, this.requestedScrollbackBytes);
    if (next === this.#scrollbackBytesLimit) return;
    const held = this.#terminal.scrollbackPageBytes();
    this.#terminal.setScrollbackLimits(next, this.#scrollbackLines);
    this.#scrollbackBytesLimit = next;
    if (this.#terminal.scrollbackPageBytes() >= held) return;
    this.#blockMatch = null;
    this.#contentRevision += 1;
    this.#scrollPositionValue = null;
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }

  get cols(): number { this.#assertLive(); return this.#colsValue; }
  get rows(): number { this.#assertLive(); return this.#rowsValue; }

  presentationSuppressed(): boolean {
    this.#assertLive();
    return this.#promptPresentation.suppressed || this.#resizePromptHold.suppressed || this.#synchronizedOutputPresentation.suppressed;
  }
  promptErased(): boolean { return this.#resizePromptHold.promptErased; }
  deferPresentation(): boolean {
    this.#assertLive();
    if (!this.presentationSuppressed()) return false;
    this.#damageNotificationPending = false;
    return true;
  }
  releasePresentationResources(): void { this.#assertLive(); this.#buffers.release(); }
  compactPresentationResources(): void { this.#assertLive(); this.#buffers.compact(); }

  setColors(foreground: number, background: number, cursor: number, palette: readonly number[]): boolean {
    this.#assertLive();
    this.#terminal.setDefaultColors(foreground, background, cursor);
    this.#terminal.setPalette(encodePalette(palette));
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
    return true;
  }

  write(bytes: Uint8Array): void {
    this.#assertLive();
    if (bytes.byteLength === 0) return;
    this.#blockMatch = null;
    this.#terminal.write(bytes);
    this.#writeCount += 1;
    this.#contentRevision += 1;
    this.#scrollPositionValue = null;
    this.#buffers.invalidate();
    this.#buffers.damageNeedsResolution = true;
    this.#refreshModes();
    this.#writeDepth++;
    try {
      this.#drainReplies();
      this.#drainEvents();
      this.#synchronizedOutputPresentation.observe(this.#modesValue.synchronizedOutput);
    } finally { this.#writeDepth--; }
    this.#notifyDamage();
  }

  resize(cols: number, rows: number): void {
    this.#assertLive();
    validateDimensions(cols, rows);
    if (cols === this.#colsValue && rows === this.#rowsValue) return;
    this.#terminal.resize(cols, rows);
    this.#blockMatch = null;
    this.#colsValue = cols;
    this.#rowsValue = rows;
    this.#contentRevision += 1;
    this.#scrollPositionValue = null;
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#resizePromptHold.resized(this.#modesValue.alternateScreen);
    this.#notifyDamage();
  }

  setPixelSize(widthPx: number, heightPx: number): void {
    this.#assertLive();
    if (widthPx <= 0 || heightPx <= 0) return;
    this.#terminal.setPixelSize(widthPx, heightPx);
  }
  setSearchQuery(query: string): GhosttySearchStatus { this.#assertLive(); this.#searchRevision = -1; return this.#terminal.setSearchQuery(query); }
  clearSearch(): void { this.#assertLive(); this.#terminal.clearSearch(); }
  stepSearch(budget?: number): GhosttySearchStatus {
    this.#assertLive();
    const status = this.#terminal.stepSearch(budget);
    this.#searchRevision = status.complete ? this.#contentRevision : -1;
    return status;
  }
  searchNeedsRefresh(): boolean { return this.#searchRevision !== this.#contentRevision; }

  selectSearchMatch(direction: "next" | "previous"): GhosttySearchStatus {
    this.#assertLive();
    if (this.searchNeedsRefresh()) {
      const current = this.stepSearch(1);
      if (!current.complete || !current.totalMatches) return current;
    }
    const status = this.#terminal.selectSearchMatch(direction);
    this.#scrollPositionValue = null;
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
    return status;
  }

  searchViewportMatches(): readonly GhosttySearchViewportSpan[] {
    this.#assertLive();
    const spans = this.#terminal.searchViewportMatches();
    const match = this.#blockMatch;
    if (!match) return spans;
    const row = match.line - this.viewportOriginLine();
    if (row < 0 || row >= this.rows) return spans;
    return [...spans, { row, startColumn: match.col, endColumn: match.col + match.len, selected: true }];
  }

  consumeDamage(): TerminalDamage { this.#assertLive(); const d = this.#buffers.consumeDamage(); this.#damageNotificationPending = false; return d; }
  renderFormat(): GhosttyRenderFormat { this.#assertLive(); return this.#buffers.renderFormatValue; }
  consumeGpuFrame(options: GhosttyGpuFrameOptions = {}): GhosttyGpuFrame & { readonly memory: WebAssembly.Memory } {
    this.#assertLive();
    const frame = this.#buffers.consumeGpuFrame(options);
    this.#damageNotificationPending = false;
    return frame;
  }
  viewport(): PackedTerminalViewport { this.#assertLive(); return this.#buffers.viewport(); }
  renderCells(): TerminalCellReader { this.#assertLive(); return this.#buffers.renderCells(); }

  cursor(): TerminalCursor {
    this.#assertLive();
    const cursor = this.#buffers.ensureCurrentState().cursor;
    return { x: cursor.column, y: cursor.row, visible: cursor.visible, blinking: cursor.blinking, style: cursor.style };
  }
  setCursorOptions(style: "block" | "underline" | "bar", blinking: boolean): void {
    this.#assertLive();
    this.#terminal.setCursorOptions(style, blinking);
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }

  grapheme(row: number, column: number): string {
    this.#assertLive();
    if (row < 0 || row >= this.#rowsValue || column < 0 || column >= this.#colsValue) return "";
    if (this.#buffers.renderFormatValue === "gpu") return this.#readBufferLine(this.viewportOriginLine() + row).cells[column] ?? "";
    const state = this.#buffers.ensureRenderState();
    return this.#terminal.graphemeAt(state, row * state.cols + column);
  }

  linkSource(): ViewportLinkSource {
    this.#assertLive();
    const state = this.#buffers.ensureCurrentState();
    return {
      cols: state.cols, rows: state.rows, revision: this.#contentRevision,
      origin: this.viewportOriginLine(), cellCount: state.cellCount,
      linkIds: state.linkIds, rowWrapped: state.rowWrapped,
      hyperlinkAt: (index) => this.#terminal.hyperlinkAt(state, index),
      readLines: (first, last) => this.#readBufferLines(first, last),
    };
  }

  scrollPosition(): ScrollPosition {
    this.#assertLive();
    this.#scrollPositionValue ??= scrollPositionFromScrollbar(this.#terminal.scrollbar());
    return this.#scrollPositionValue;
  }
  scrollBy(lines: number): boolean {
    this.#assertLive();
    if (!Number.isFinite(lines) || lines === 0) return false;
    return this.scrollTo(this.scrollPosition().offset - Math.trunc(lines));
  }
  scrollTo(offset: number): boolean {
    this.#assertLive();
    const current = this.scrollPosition();
    const next = this.modes().alternateScreen ? 0 : clampInteger(Math.round(offset), 0, current.history);
    if (next === current.offset) return false;
    this.#terminal.scrollViewportTo(current.history - next);
    this.#searchRevision = -1;
    this.#scrollPositionValue = { offset: next, history: current.history };
    this.#buffers.invalidate();
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
    return true;
  }
  scrollToBottom(): boolean { return this.scrollTo(0); }

  clear(): void { this.#assertLive(); this.setSelection(null); this.write(clearTerminalBufferSequence(this.cursor())); }
  revision(): number { this.#assertLive(); return this.#contentRevision; }
  viewportOriginLine(): number { const { history, offset } = this.scrollPosition(); return history - offset; }
  bufferLineAtViewportRow(row: number): number { return this.viewportOriginLine() + clampInteger(row, 0, Math.max(0, this.#rowsValue - 1)); }
  enableSemanticMarkers(enabled: boolean): void { this.#assertLive(); this.#terminal.enableSemanticMarkers(enabled); }
  semanticMarkerColumn(id: number): number | null { this.#assertLive(); return this.#terminal.semanticMarkerColumn(id); }
  semanticMarkerLine(id: number): number | null { this.#assertLive(); return this.#terminal.semanticMarkerLine(id); }
  readTextRange(startLine: number, endLine: number, startCol?: number, endCol?: number): string {
    this.#assertLive();
    return this.#terminal.readTextRange(startLine, endLine, startCol, endCol);
  }
  blockSearchActive(): boolean { return this.#blockMatch !== null; }
  setBlockSearchMatch(match: { line: number; col: number; len: number } | null): void {
    this.#blockMatch = match;
    this.#buffers.pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }
  readCellLine(line: number): readonly string[] { return this.#readBufferLine(line).cells; }
  bufferCursorLine(): number { this.#assertLive(); return this.#terminal.bufferCursorLine(); }
  bufferCursorColumn(): number { this.#assertLive(); return this.#terminal.bufferCursorColumn(); }
  wordRangeAt(point: TerminalBufferPoint): { readonly start: number; readonly end: number } {
    this.#assertLive();
    return computeWordRange(this.#readBufferLine(point.line).cells, this.#colsValue, point.column);
  }
  lineEndColumn(line: number): number {
    this.#assertLive();
    const cells = this.#readBufferLine(line).cells;
    for (let column = cells.length - 1; column >= 0; column -= 1) if (cells[column].trim() !== "") return column;
    return 0;
  }
  selectionText(selection: TerminalBufferSelection): string {
    this.#assertLive();
    if (this.#terminal.selection()) return this.#terminal.selectionText();
    return formatSelectionText(selection, this.#colsValue, (a, b) => this.#readBufferLines(a, b));
  }
  setSelection(selection: TerminalBufferSelection | null): void {
    this.#assertLive();
    const previous = this.#terminal.selection();
    this.#terminal.setSelection(selection);
    const origin = this.viewportOriginLine();
    this.#buffers.pendingDamage = mergeDamage(
      this.#buffers.pendingDamage,
      mergeDamage(selectionDamage(previous, origin, this.#rowsValue), selectionDamage(selection, origin, this.#rowsValue)),
    );
    this.#notifyDamage();
  }
  trackedSelection(): TerminalBufferSelection | null { this.#assertLive(); return this.#terminal.selection(); }
  encodeKey(event: KeyEvent): Uint8Array { this.#assertLive(); return this.#terminal.encodeKey(event); }
  kittyKeyboardFlags(): number { this.#assertLive(); return this.#terminal.kittyKeyboardFlags(); }
  mode(mode: number, isAnsi = false): boolean { this.#assertLive(); return this.#terminal.mode(mode, isAnsi); }
  modes(): TerminalModes { this.#assertLive(); this.#refreshModes(); return this.#modesValue; }

  #refreshModes(): void {
    const modeBits = this.#terminal.modeBits();
    if (modeBits === this.#modeBitsValue) return;
    this.#modeBitsValue = modeBits;
    this.#modesValue = modesFromBits(modeBits);
  }
  readText(maxLines: number): string {
    this.#assertLive();
    const requestedLines = Math.max(0, Math.floor(maxLines));
    if (requestedLines === 0) return "";
    const totalLines = this.#terminal.scrollbar().total;
    return this.#terminal.readTextRange(Math.max(0, totalLines - requestedLines), totalLines - 1).trimEnd();
  }
  subscribeDamage(listener: () => void): () => void {
    this.#assertLive();
    this.#damageListeners.add(listener);
    return () => this.#damageListeners.delete(listener);
  }
  setReplySink(sink: ((bytes: Uint8Array) => void) | null): void {
    this.#assertLive();
    this.#replySink = sink;
    if (sink) this.#drainReplies();
  }
  diagnostics(): TerminalModelDiagnostics {
    const scrollbar = this.#disposed ? { total: 0, length: 0 } : this.#terminal.scrollbar();
    const resources = this.#disposed ? null : this.#terminal.resourceStats();
    return {
      backend: this.backend, cols: this.#colsValue, rows: this.#rowsValue,
      scrollbackLines: Math.max(0, scrollbar.total - scrollbar.length),
      disposed: this.#disposed, writes: this.#writeCount,
      renderStateUpdates: this.#buffers.renderStateUpdateCount,
      bridgeCellCapacity: resources?.cellCapacity ?? 0,
      bridgeRowCapacity: resources?.rowCapacity ?? 0,
      renderStateResets: resources?.renderStateResets ?? 0,
    };
  }
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#damageListeners.clear();
    this.#replySink = null;
    this.#eventSink = null;
    this.#buffers.dispose();
    this.#blockMatch = null;
    this.#promptPresentation.dispose();
    this.#resizePromptHold.dispose();
    this.#synchronizedOutputPresentation.dispose();
    const callback = this.#onDispose;
    this.#onDispose = null;
    try { this.#terminal.dispose(); } finally { callback?.(); }
  }

  #readBufferLine(line: number): BufferLine {
    const scrollbar = this.#terminal.scrollbar();
    if (scrollbar.total === 0) return emptyBufferLine(this.#colsValue);
    const safeLine = clampInteger(line, 0, scrollbar.total - 1);
    return this.#readBufferLines(safeLine, safeLine).get(safeLine) ?? emptyBufferLine(this.#colsValue);
  }
  #readBufferLines(firstLine: number, lastLine: number): Map<number, BufferLine> {
    const result = new Map<number, BufferLine>();
    const total = this.#terminal.scrollbar().total;
    if (total === 0 || lastLine < firstLine) return result;
    const first = clampInteger(firstLine, 0, total - 1);
    const last = clampInteger(lastLine, first, total - 1);
    const lines = this.#terminal.readLines(first, last);
    for (let index = 0; index < lines.length; index += 1) result.set(first + index, lines[index]);
    return result;
  }
  #drainReplies(): void {
    if (!this.#replySink) return;
    const bytes = this.#terminal.drainOutputBytes();
    if (bytes.byteLength > 0) this.#replySink(bytes);
  }
  #drainEvents(): void {
    const events = this.#terminal.drainEvents();
    for (const event of events) {
      if (event.type === "synchronized-output-reset") this.#synchronizedOutputPresentation.observe(false);
      this.#promptPresentation.observe(event);
      this.#resizePromptHold.observe(event);
      this.#eventSink?.(event);
    }
  }
  #notifyDamage(): void {
    if (this.#writeDepth > 0 || this.#damageNotificationPending || this.#damageListeners.size === 0 || this.presentationSuppressed()) return;
    this.#damageNotificationPending = true;
    for (const listener of this.#damageListeners) listener();
  }
  #assertLive(): void { if (this.#disposed) throw new Error("Ghostty terminal model is disposed"); }
}
