import type { ViewportLinkSource } from "@/features/terminal/ghostty/core/ViewportLinkResolver";
import type {
  PackedTerminalViewport,
  TerminalCursor,
  TerminalDamage,
  TerminalModelDiagnostics,
  TerminalModes,
} from "@/features/terminal/backend/contracts";
import {
  validateDimensions,
  type TyllerGhostty,
  type TyllerGhosttyGpuRenderState,
  type TyllerGhosttyRenderBase,
  type TyllerGhosttyRenderState,
  type TyllerGhosttyTerminal,
} from "@tyller/ghostty-core/adapted";
import type {
  GhosttyTerminalConfig,
  GhosttyTerminalEvent,
  KeyEvent,
} from "@tyller/ghostty-core/protocol";
import { PromptPresentationGate } from "./core/PromptPresentationGate";
import { ResizePromptHold } from "./core/ResizePromptHold";
import { CELL_STRIDE, type TerminalCellReader } from "./core/packedCells";
import { SynchronizedOutputPresentationGate } from "./core/SynchronizedOutputPresentationGate";
import {
  MIN_SCROLLBACK_BYTES,
  normalizeScrollbackLines,
  requestedScrollbackBytes,
} from "./core/scrollbackBudget";
import { clearTerminalBufferSequence } from "./core/terminalActions";
import type {
  GhosttyGpuFrame,
  GhosttyGpuFrameOptions,
  GhosttyRenderFormat,
  GhosttySearchStatus,
  GhosttySearchViewportSpan,
  GhosttyTerminalModelApi,
  GhosttyTerminalModelOptions,
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "./ghosttyTerminalModel";
import {
  type BufferLine,
  DEFAULT_MODES,
  FULL_DAMAGE,
  GhosttyRenderCellView,
  NO_DAMAGE,
  NO_GLYPHS,
  NO_RANGES,
  type ScrollPosition,
  clampInteger,
  damageFromRenderState,
  emptyBufferLine,
  encodePalette,
  mergeDamage,
  modesFromBits,
  normalizeBufferSelection,
  rendererFlags,
  rendererWidth,
  scrollPositionFromScrollbar,
  selectionDamage,
  wordCategory,
} from "./adaptedModelHelpers";

type AdaptedGhosttyTerminalModelOptions = GhosttyTerminalModelOptions & {
  /** Initial scrollback byte limit when the global budget grants less than requested. */
  readonly scrollbackByteLimit?: number;
};

/**
 * Tyller-owned model adapter for the current Ghostty terminal and render-state
 * implementation. The terminal model is independent from GPU surfaces so it
 * survives RendererPool lease release and keeps parsing hidden-tab output.
 *
 * Each model owns a private WebAssembly instance. `dispose()` drops it, so the
 * linear memory (scrollback included) is returned to the operating system once
 * the caller also drops its reference to the model.
 */
export class AdaptedGhosttyTerminalModel implements GhosttyTerminalModelApi {
  readonly backend: GhosttyTerminalModelOptions["backend"];
  /** Scrollback bytes the configuration asks for, before the global budget. */
  readonly requestedScrollbackBytes: number;

  readonly #terminal: TyllerGhosttyTerminal;
  #blockMatch: { line: number; col: number; len: number } | null = null;
  readonly #directCellReader = new GhosttyRenderCellView();
  readonly #damageListeners = new Set<() => void>();
  #replySink: ((bytes: Uint8Array) => void) | null;
  #eventSink: ((event: GhosttyTerminalEvent) => void) | null;
  #onDispose: (() => void) | null;
  #pendingDamage: TerminalDamage = FULL_DAMAGE;
  #renderState: TyllerGhosttyRenderState | null = null;
  #gpuState: TyllerGhosttyGpuRenderState | null = null;
  #renderFormatValue: GhosttyRenderFormat = "soa";
  /** Record changes (GPU format) accumulated across updates since the last frame. */
  #pendingCellDamage: TerminalDamage = FULL_DAMAGE;
  #renderStateCurrent = false;
  #packedViewport = new Uint8Array(0);
  #packedRenderVersion = -1;
  #renderVersion = 0;
  #contentRevision = 0;
  #searchRevision = -1;
  #writeCount = 0;
  #renderStateUpdateCount = 0;
  #presentationResourcesReleased = false;
  #writeDepth = 0;
  #damageNotificationPending = false;
  #damageNeedsResolution = false;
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

  constructor(
    ghostty: TyllerGhostty,
    options: AdaptedGhosttyTerminalModelOptions,
  ) {
    validateDimensions(options.cols, options.rows);
    this.backend = options.backend;
    this.#colsValue = options.cols;
    this.#rowsValue = options.rows;
    this.#replySink = options.onReply ?? null;
    this.#eventSink = options.onEvent ?? null;
    this.#onDispose = options.onDispose ?? null;

    this.#scrollbackLines = normalizeScrollbackLines(
      options.config?.scrollbackLimit,
    );
    this.requestedScrollbackBytes = requestedScrollbackBytes(
      this.#scrollbackLines,
      options.cols,
    );
    this.#scrollbackBytesLimit = clampInteger(
      options.scrollbackByteLimit ?? this.requestedScrollbackBytes,
      MIN_SCROLLBACK_BYTES,
      this.requestedScrollbackBytes,
    );
    this.#terminal = ghostty.createTerminal(options.cols, options.rows, {
      maxScrollbackLines: this.#scrollbackLines,
      maxScrollbackBytes: this.#scrollbackBytesLimit,
    });
    const notify = () => this.#notifyDamage();
    this.#promptPresentation = new PromptPresentationGate(notify);
    this.#resizePromptHold = new ResizePromptHold(notify);
    this.#synchronizedOutputPresentation =
      new SynchronizedOutputPresentationGate(notify);
    try {
      this.#applyConfig(options.config);
    } catch (error) {
      this.#terminal.dispose();
      throw error;
    }
  }

  isDisposed(): boolean {
    return this.#disposed;
  }

  /** The scrollback byte limit currently in force (at most the requested one). */
  get scrollbackByteLimit(): number {
    return this.#scrollbackBytesLimit;
  }

  /** Page bytes currently held by the primary screen (history plus active area). */
  scrollbackPageBytes(): number {
    this.#assertLive();
    return this.#terminal.scrollbackPageBytes();
  }

  /**
   * Applies the share of the global scrollback budget granted to this model.
   * Raising only permits growth; a limit below the bytes already held prunes
   * the oldest history immediately. The grant never exceeds what the
   * configuration requested.
   */
  setScrollbackByteLimit(bytes: number): void {
    this.#assertLive();
    const next = clampInteger(
      bytes,
      MIN_SCROLLBACK_BYTES,
      this.requestedScrollbackBytes,
    );
    if (next === this.#scrollbackBytesLimit) return;
    const held = this.#terminal.scrollbackPageBytes();
    this.#terminal.setScrollbackLimits(next, this.#scrollbackLines);
    this.#scrollbackBytesLimit = next;
    if (this.#terminal.scrollbackPageBytes() >= held) return;
    this.#blockMatch = null;
    this.#contentRevision += 1;
    this.#scrollPositionValue = null;
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }

  get cols(): number {
    this.#assertLive();
    return this.#colsValue;
  }

  get rows(): number {
    this.#assertLive();
    return this.#rowsValue;
  }

  presentationSuppressed(): boolean {
    this.#assertLive();
    return (
      this.#promptPresentation.suppressed ||
      this.#resizePromptHold.suppressed ||
      this.#synchronizedOutputPresentation.suppressed
    );
  }

  promptErased(): boolean {
    return this.#resizePromptHold.promptErased;
  }

  deferPresentation(): boolean {
    this.#assertLive();
    if (!this.presentationSuppressed()) return false;
    this.#damageNotificationPending = false;
    return true;
  }

  releasePresentationResources(): void {
    this.#assertLive();
    if (this.#presentationResourcesReleased) return;
    this.#renderState = null;
    this.#gpuState = null;
    this.#directCellReader.clear();
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#terminal.releaseRenderState();
    this.#presentationResourcesReleased = true;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
    this.#damageNeedsResolution = false;
  }

  compactPresentationResources(): void {
    this.#assertLive();
    this.#directCellReader.clear();
    this.#terminal.compactRenderState();
    this.#renderState = null;
    this.#gpuState = null;
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
    this.#damageNeedsResolution = false;
  }

  setColors(
    foreground: number,
    background: number,
    cursor: number,
    palette: readonly number[],
  ): boolean {
    this.#assertLive();
    this.#terminal.setDefaultColors(foreground, background, cursor);
    this.#terminal.setPalette(encodePalette(palette));
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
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
    this.#invalidateRenderState();
    this.#damageNeedsResolution = true;
    this.#refreshModes();
    // A write can end one prompt or synchronized update and start the next.
    // Wait for the final state before waking a renderer.
    this.#writeDepth++;
    try {
      this.#drainReplies();
      this.#drainEvents();
      this.#synchronizedOutputPresentation.observe(
        this.#modesValue.synchronizedOutput,
      );
    } finally {
      this.#writeDepth--;
    }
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
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
    // Ghostty just cleared a redrawable prompt; keep the previous frame until the shell
    // prints it again (or the deadline), instead of presenting it blank.
    this.#resizePromptHold.resized(this.#modesValue.alternateScreen);
    this.#notifyDamage();
  }

  setPixelSize(widthPx: number, heightPx: number): void {
    this.#assertLive();
    if (widthPx <= 0 || heightPx <= 0) return;
    this.#terminal.setPixelSize(widthPx, heightPx);
  }

  setSearchQuery(query: string): GhosttySearchStatus {
    this.#assertLive();
    this.#searchRevision = -1;
    return this.#terminal.setSearchQuery(query);
  }

  clearSearch(): void {
    this.#assertLive();
    this.#terminal.clearSearch();
  }

  stepSearch(budget?: number): GhosttySearchStatus {
    this.#assertLive();
    const status = this.#terminal.stepSearch(budget);
    this.#searchRevision = status.complete ? this.#contentRevision : -1;
    return status;
  }

  searchNeedsRefresh(): boolean {
    return this.#searchRevision !== this.#contentRevision;
  }

  selectSearchMatch(direction: "next" | "previous"): GhosttySearchStatus {
    this.#assertLive();
    // A write or resize can leave the previous screen's matches visible
    // until the next search step. Do not follow stale buffer positions.
    if (this.searchNeedsRefresh()) {
      const current = this.stepSearch(1);
      if (!current.complete || !current.totalMatches) return current;
    }
    const status = this.#terminal.selectSearchMatch(direction);
    this.#scrollPositionValue = null;
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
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
    return [
      ...spans,
      {
        row,
        startColumn: match.col,
        endColumn: match.col + match.len,
        selected: true,
      },
    ];
  }

  consumeDamage(): TerminalDamage {
    this.#assertLive();
    let damage = this.#pendingDamage;
    if (this.#damageNeedsResolution) {
      damage = mergeDamage(
        damage,
        damageFromRenderState(this.#ensureRenderState()),
      );
    } else if (damage.kind !== "none") {
      this.#ensureRenderState();
    }
    this.#pendingDamage = NO_DAMAGE;
    this.#damageNeedsResolution = false;
    this.#damageNotificationPending = false;
    return damage;
  }

  renderFormat(): GhosttyRenderFormat {
    this.#assertLive();
    return this.#renderFormatValue;
  }

  consumeGpuFrame(
    options: GhosttyGpuFrameOptions = {},
  ): GhosttyGpuFrame & { readonly memory: WebAssembly.Memory } {
    this.#assertLive();
    const state = this.#ensureGpuState();

    const cellDamage = options.resync ? FULL_DAMAGE : this.#pendingCellDamage;
    const damage = options.resync
      ? FULL_DAMAGE
      : mergeDamage(this.#pendingDamage, cellDamage);
    this.#pendingDamage = NO_DAMAGE;
    this.#pendingCellDamage = NO_DAMAGE;
    this.#damageNeedsResolution = false;
    this.#damageNotificationPending = false;

    // Read the pending window now: `state.newGlyphs` is a snapshot from the
    // update, which an earlier frame may already have delivered.
    const pending = options.resync
      ? this.#terminal.gpuGlyphTable()
      : this.#terminal.pendingGpuGlyphs();
    const newGlyphs = pending.isEmpty ? NO_GLYPHS : pending.toArray();
    this.#terminal.acknowledgeGpuGlyphs();

    const fullDamage = cellDamage.kind === "full";
    return {
      rows: state.rows,
      cols: state.cols,
      epoch: state.epoch,
      fullDamage,
      dirtyRanges: fullDamage
        ? [{ start: 0, end: state.rows - 1 }]
        : cellDamage.kind === "rows"
          ? cellDamage.ranges
          : NO_RANGES,
      damage,
      cells: state.cellsBytes,
      memory: this.#terminal.wasmMemory,
      blinkingCells: state.blinkingCells,
      glyphCount: state.glyphCount,
      newGlyphs,
    };
  }

  viewport(): PackedTerminalViewport {
    this.#assertLive();
    const state = this.#ensureRenderState();
    if (this.#packedRenderVersion !== this.#renderVersion) {
      this.#packRenderState(state);
      this.#packedRenderVersion = this.#renderVersion;
    }
    return {
      bytes: this.#packedViewport,
      cellCount: state.cellCount,
      cellStride: CELL_STRIDE,
      cols: state.cols,
      rows: state.rows,
    };
  }

  renderCells(): TerminalCellReader {
    this.#assertLive();
    this.#directCellReader.update(this.#ensureRenderState());
    return this.#directCellReader;
  }

  cursor(): TerminalCursor {
    this.#assertLive();
    const cursor = this.#ensureCurrentState().cursor;
    return {
      x: cursor.column,
      y: cursor.row,
      visible: cursor.visible,
      blinking: cursor.blinking,
      style: cursor.style,
    };
  }

  setCursorOptions(
    style: "block" | "underline" | "bar",
    blinking: boolean,
  ): void {
    this.#assertLive();
    this.#terminal.setCursorOptions(style, blinking);
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }

  grapheme(row: number, column: number): string {
    this.#assertLive();
    if (
      row < 0 ||
      row >= this.#rowsValue ||
      column < 0 ||
      column >= this.#colsValue
    ) {
      return "";
    }
    if (this.#renderFormatValue === "gpu") {
      const line = this.#readBufferLine(this.viewportOriginLine() + row);
      return line.cells[column] ?? "";
    }
    const state = this.#ensureRenderState();
    return this.#terminal.graphemeAt(state, row * state.cols + column);
  }

  /**
   * The cell data link lookups read. Scanning for links lives in the chunk that
   * loads on the first hover with the modifier held, not in this model.
   */
  linkSource(): ViewportLinkSource {
    this.#assertLive();
    const state = this.#ensureCurrentState();
    return {
      cols: state.cols,
      rows: state.rows,
      revision: this.#contentRevision,
      origin: this.viewportOriginLine(),
      cellCount: state.cellCount,
      linkIds: state.linkIds,
      rowWrapped: state.rowWrapped,
      hyperlinkAt: (index) => this.#terminal.hyperlinkAt(state, index),
      readLines: (first, last) => this.#readBufferLines(first, last),
    };
  }

  scrollPosition(): ScrollPosition {
    this.#assertLive();
    this.#scrollPositionValue ??= scrollPositionFromScrollbar(
      this.#terminal.scrollbar(),
    );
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
    const next = this.modes().alternateScreen
      ? 0
      : clampInteger(Math.round(offset), 0, current.history);
    if (next === current.offset) return false;

    this.#terminal.scrollViewportTo(current.history - next);
    this.#searchRevision = -1;
    this.#scrollPositionValue = { offset: next, history: current.history };
    this.#invalidateRenderState();
    this.#pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
    return true;
  }

  scrollToBottom(): boolean {
    return this.scrollTo(0);
  }

  clear(): void {
    this.#assertLive();
    this.setSelection(null);
    this.write(clearTerminalBufferSequence(this.cursor()));
  }

  revision(): number {
    this.#assertLive();
    return this.#contentRevision;
  }

  viewportOriginLine(): number {
    // The scrollbar counts rows from the bottom. Hit testing counts from the top.
    const { history, offset } = this.scrollPosition();
    return history - offset;
  }

  bufferLineAtViewportRow(row: number): number {
    return (
      this.viewportOriginLine() +
      clampInteger(row, 0, Math.max(0, this.#rowsValue - 1))
    );
  }

  enableSemanticMarkers(enabled: boolean): void {
    this.#assertLive();
    this.#terminal.enableSemanticMarkers(enabled);
  }

  semanticMarkerColumn(id: number): number | null {
    this.#assertLive();
    return this.#terminal.semanticMarkerColumn(id);
  }

  semanticMarkerLine(id: number): number | null {
    this.#assertLive();
    return this.#terminal.semanticMarkerLine(id);
  }

  readTextRange(
    startLine: number,
    endLine: number,
    startCol?: number,
    endCol?: number,
  ): string {
    this.#assertLive();
    return this.#terminal.readTextRange(startLine, endLine, startCol, endCol);
  }

  blockSearchActive(): boolean {
    return this.#blockMatch !== null;
  }

  setBlockSearchMatch(
    match: { line: number; col: number; len: number } | null,
  ): void {
    this.#blockMatch = match;
    this.#pendingDamage = FULL_DAMAGE;
    this.#notifyDamage();
  }

  readCellLine(line: number): readonly string[] {
    return this.#readBufferLine(line).cells;
  }

  bufferCursorLine(): number {
    this.#assertLive();
    return this.#terminal.bufferCursorLine();
  }

  bufferCursorColumn(): number {
    this.#assertLive();
    return this.#terminal.bufferCursorColumn();
  }

  wordRangeAt(point: TerminalBufferPoint): {
    readonly start: number;
    readonly end: number;
  } {
    this.#assertLive();
    const cells = this.#readBufferLine(point.line).cells;
    const column = clampInteger(point.column, 0, this.#colsValue - 1);
    const category = wordCategory(cells[column] ?? "");
    let start = column;
    let end = column;
    while (start > 0 && wordCategory(cells[start - 1] ?? "") === category) {
      start -= 1;
    }
    while (
      end + 1 < this.#colsValue &&
      wordCategory(cells[end + 1] ?? "") === category
    ) {
      end += 1;
    }
    return { start, end };
  }

  lineEndColumn(line: number): number {
    this.#assertLive();
    const cells = this.#readBufferLine(line).cells;
    for (let column = cells.length - 1; column >= 0; column -= 1) {
      if (cells[column].trim() !== "") return column;
    }
    return 0;
  }

  selectionText(selection: TerminalBufferSelection): string {
    this.#assertLive();
    if (this.#terminal.selection()) return this.#terminal.selectionText();
    const normalized = normalizeBufferSelection(selection);
    const snapshots = this.#readBufferLines(
      normalized.start.line,
      normalized.end.line,
    );
    const lines: string[] = [];

    for (
      let line = normalized.start.line;
      line <= normalized.end.line;
      line += 1
    ) {
      const snapshot = snapshots.get(line) ?? emptyBufferLine(this.#colsValue);
      const startColumn = selection.rectangular
        ? normalized.left
        : line === normalized.start.line
          ? normalized.start.column
          : 0;
      const endColumn = selection.rectangular
        ? normalized.right
        : line === normalized.end.line
          ? normalized.end.column
          : this.#colsValue - 1;
      let value = "";
      for (let column = startColumn; column <= endColumn; column += 1) {
        value += snapshot.cells[column] ?? "";
      }
      const text = value.trimEnd();
      if (lines.length > 0 && !selection.rectangular && snapshot.wrapped) {
        lines[lines.length - 1] += text;
      } else {
        lines.push(text);
      }
    }
    return lines.join("\n");
  }

  setSelection(selection: TerminalBufferSelection | null): void {
    this.#assertLive();
    const previous = this.#terminal.selection();
    this.#terminal.setSelection(selection);
    const origin = this.viewportOriginLine();
    this.#pendingDamage = mergeDamage(
      this.#pendingDamage,
      mergeDamage(
        selectionDamage(previous, origin, this.#rowsValue),
        selectionDamage(selection, origin, this.#rowsValue),
      ),
    );
    this.#notifyDamage();
  }

  trackedSelection(): TerminalBufferSelection | null {
    this.#assertLive();
    return this.#terminal.selection();
  }

  encodeKey(event: KeyEvent): Uint8Array {
    this.#assertLive();
    return this.#terminal.encodeKey(event);
  }

  kittyKeyboardFlags(): number {
    this.#assertLive();
    return this.#terminal.kittyKeyboardFlags();
  }

  mode(mode: number, isAnsi = false): boolean {
    this.#assertLive();
    return this.#terminal.mode(mode, isAnsi);
  }

  modes(): TerminalModes {
    this.#assertLive();
    this.#refreshModes();
    return this.#modesValue;
  }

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

    const scrollbar = this.#terminal.scrollbar();
    const totalLines = scrollbar.total;
    const firstLine = Math.max(0, totalLines - requestedLines);
    return this.#terminal.readTextRange(firstLine, totalLines - 1).trimEnd();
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
    const scrollbar = this.#disposed
      ? { total: 0, length: 0 }
      : this.#terminal.scrollbar();
    const resources = this.#disposed ? null : this.#terminal.resourceStats();
    return {
      backend: this.backend,
      cols: this.#colsValue,
      rows: this.#rowsValue,
      scrollbackLines: Math.max(0, scrollbar.total - scrollbar.length),
      disposed: this.#disposed,
      writes: this.#writeCount,
      renderStateUpdates: this.#renderStateUpdateCount,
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
    this.#renderState = null;
    this.#gpuState = null;
    this.#directCellReader.clear();
    this.#blockMatch = null;
    this.#packedViewport = new Uint8Array(0);
    this.#promptPresentation.dispose();
    this.#resizePromptHold.dispose();
    this.#synchronizedOutputPresentation.dispose();
    const callback = this.#onDispose;
    this.#onDispose = null;
    try {
      this.#terminal.dispose();
    } finally {
      callback?.();
    }
  }

  #applyConfig(config: GhosttyTerminalConfig | undefined): void {
    if (!config) return;
    if (
      config.fgColor !== undefined ||
      config.bgColor !== undefined ||
      config.cursorColor !== undefined
    ) {
      this.#terminal.setDefaultColors(
        config.fgColor ?? 0xffff_ffff,
        config.bgColor ?? 0xffff_ffff,
        config.cursorColor ?? 0xffff_ffff,
      );
    }
    if (config.palette && config.palette.length > 0) {
      this.#terminal.setPalette(encodePalette(config.palette));
    }
    if (config.cursorStyle !== undefined || config.cursorBlink !== undefined) {
      this.#terminal.setCursorOptions(
        config.cursorStyle ?? "block",
        config.cursorBlink ?? false,
      );
    }
  }

  /** Render state in whichever format the model currently produces. */
  #ensureCurrentState(): TyllerGhosttyRenderBase {
    return this.#renderFormatValue === "gpu"
      ? this.#ensureGpuState()
      : this.#ensureRenderState();
  }

  #ensureRenderState(): TyllerGhosttyRenderState {
    if (this.#renderFormatValue !== "soa") this.#switchRenderFormat("soa");
    const state = this.#renderState;
    if (
      !this.#renderStateCurrent ||
      !state ||
      state.codepoints.buffer.byteLength === 0
    ) {
      this.#renderState = this.#terminal.updateRenderState();
      this.#renderStateCurrent = true;
      this.#renderVersion += 1;
      this.#renderStateUpdateCount += 1;
      this.#presentationResourcesReleased = false;
      // Dirty rows describe only the latest update; keep earlier ones that no
      // frame has consumed yet (for example after a hover forced an update).
      if (this.#damageNeedsResolution) {
        this.#pendingDamage = mergeDamage(
          this.#pendingDamage,
          damageFromRenderState(this.#renderState),
        );
      }
    }
    const current = this.#renderState;
    if (!current) throw new Error("Ghostty render state is unavailable");
    return current;
  }

  #ensureGpuState(): TyllerGhosttyGpuRenderState {
    if (this.#renderFormatValue !== "gpu") this.#switchRenderFormat("gpu");
    const state = this.#gpuState;
    if (!this.#renderStateCurrent || !state) {
      const next = this.#terminal.updateGpuRenderState();
      this.#gpuState = next;
      this.#renderStateCurrent = true;
      this.#renderVersion += 1;
      this.#renderStateUpdateCount += 1;
      this.#presentationResourcesReleased = false;
      // Exact dirtiness is per update; accumulate it until a frame consumes it.
      this.#pendingCellDamage = mergeDamage(
        this.#pendingCellDamage,
        damageFromRenderState(next),
      );
      return next;
    }
    // Any WASM allocation (another terminal's output, a line read) can grow
    // the shared memory and detach every earlier view; the records themselves
    // are intact, so re-read the views without updating.
    if (state.cellsBytes.buffer !== this.#terminal.wasmMemory.buffer) {
      this.#gpuState = this.#terminal.readGpuRenderState();
      return this.#gpuState;
    }
    return state;
  }

  #switchRenderFormat(format: GhosttyRenderFormat): void {
    this.#terminal.setRenderFormat(format);
    this.#renderFormatValue = format;
    this.#renderState = null;
    this.#gpuState = null;
    this.#directCellReader.clear();
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
  }

  #invalidateRenderState(): void {
    this.#renderStateCurrent = false;
  }

  #packRenderState(state: TyllerGhosttyRenderState): void {
    const byteLength = state.cellCount * CELL_STRIDE;
    if (this.#packedViewport.byteLength !== byteLength) {
      this.#packedViewport = new Uint8Array(byteLength);
    }
    const bytes = this.#packedViewport;
    const words = new Uint32Array(
      bytes.buffer,
      bytes.byteOffset,
      byteLength / 4,
    );
    const halves = new Uint16Array(
      bytes.buffer,
      bytes.byteOffset,
      byteLength / 2,
    );

    for (let index = 0; index < state.cellCount; index += 1) {
      const cellOffset = index * CELL_STRIDE;
      const colorOffset = index * 4;
      words[index * 4] = state.codepoints[index];
      bytes[cellOffset + 4] = state.foregroundRgba[colorOffset];
      bytes[cellOffset + 5] = state.foregroundRgba[colorOffset + 1];
      bytes[cellOffset + 6] = state.foregroundRgba[colorOffset + 2];
      bytes[cellOffset + 7] = state.backgroundRgba[colorOffset];
      bytes[cellOffset + 8] = state.backgroundRgba[colorOffset + 1];
      bytes[cellOffset + 9] = state.backgroundRgba[colorOffset + 2];
      bytes[cellOffset + 10] = rendererFlags(
        state.styleFlags[index],
        state.underlineStyles[index],
      );
      bytes[cellOffset + 11] = rendererWidth(state.widths[index]);
      halves[index * 8 + 6] = Math.min(0xffff, state.linkIds[index]);
      bytes[cellOffset + 14] = Math.min(0xff, state.graphemeLengths[index]);
      bytes[cellOffset + 15] = 0;
    }
  }

  #readBufferLine(line: number): BufferLine {
    const scrollbar = this.#terminal.scrollbar();
    if (scrollbar.total === 0) return emptyBufferLine(this.#colsValue);
    const safeLine = clampInteger(line, 0, scrollbar.total - 1);
    return (
      this.#readBufferLines(safeLine, safeLine).get(safeLine) ??
      emptyBufferLine(this.#colsValue)
    );
  }

  #readBufferLines(
    firstLine: number,
    lastLine: number,
  ): Map<number, BufferLine> {
    const result = new Map<number, BufferLine>();
    const total = this.#terminal.scrollbar().total;
    if (total === 0 || lastLine < firstLine) return result;

    const first = clampInteger(firstLine, 0, total - 1);
    const last = clampInteger(lastLine, first, total - 1);
    // Decoded straight from the screen: the viewport, the render state and
    // pending damage are untouched, and no presentation buffers are rebuilt.
    const lines = this.#terminal.readLines(first, last);
    for (let index = 0; index < lines.length; index += 1) {
      result.set(first + index, lines[index]);
    }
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
      if (event.type === "synchronized-output-reset")
        this.#synchronizedOutputPresentation.observe(false);
      this.#promptPresentation.observe(event);
      this.#resizePromptHold.observe(event);
      this.#eventSink?.(event);
    }
  }

  #notifyDamage(): void {
    if (
      this.#writeDepth > 0 ||
      this.#damageNotificationPending ||
      this.#damageListeners.size === 0 ||
      this.presentationSuppressed()
    ) {
      return;
    }
    this.#damageNotificationPending = true;
    for (const listener of this.#damageListeners) listener();
  }

  #assertLive(): void {
    if (this.#disposed) throw new Error("Ghostty terminal model is disposed");
  }
}
