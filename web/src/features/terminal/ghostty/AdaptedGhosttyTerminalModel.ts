import type {
  PackedTerminalViewport,
  TerminalCursor,
  TerminalDamage,
  TerminalModelDiagnostics,
} from "@/features/terminal/backend/contracts";
import type { ViewportLinkSource } from "@/features/terminal/ghostty/core/ViewportLinkResolver";
import {
  type TyllerGhostty,
  validateDimensions,
} from "@tyller/ghostty-core/adapted";
import type { GhosttyTerminalEvent } from "@tyller/ghostty-core/protocol";
import { AdaptedPresentation } from "./AdaptedPresentation";
import { AdaptedRenderState } from "./AdaptedRenderState";
import { AdaptedTerminalReader } from "./AdaptedTerminalReader";
import { readBufferLines } from "./adaptedBufferText";
import {
  clampInteger,
  encodePalette,
  FULL_DAMAGE,
  mergeDamage,
  selectionDamage,
} from "./adaptedModelHelpers";
import { applyTerminalConfig } from "./applyTerminalConfig";
import type { TerminalCellReader } from "./core/packedCells";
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
  TerminalBufferSelection,
} from "./ghosttyTerminalModel";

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
export class AdaptedGhosttyTerminalModel
  extends AdaptedTerminalReader
  implements GhosttyTerminalModelApi
{
  readonly backend: GhosttyTerminalModelOptions["backend"];
  /** Scrollback bytes the configuration asks for, before the global budget. */
  readonly requestedScrollbackBytes: number;

  #blockMatch: { line: number; col: number; len: number } | null = null;
  #replySink: ((bytes: Uint8Array) => void) | null;
  #eventSink: ((event: GhosttyTerminalEvent) => void) | null;
  #onDispose: (() => void) | null;
  readonly #render: AdaptedRenderState;
  #contentRevision = 0;
  #searchRevision = -1;
  #writeCount = 0;
  readonly #presentation = new AdaptedPresentation();
  readonly #scrollbackLines: number;
  #scrollbackBytesLimit: number;

  constructor(
    ghostty: TyllerGhostty,
    options: AdaptedGhosttyTerminalModelOptions,
  ) {
    validateDimensions(options.cols, options.rows);
    const scrollbackLines = normalizeScrollbackLines(
      options.config?.scrollbackLimit,
    );
    const requested = requestedScrollbackBytes(scrollbackLines, options.cols);
    const scrollbackBytes = clampInteger(
      options.scrollbackByteLimit ?? requested,
      MIN_SCROLLBACK_BYTES,
      requested,
    );
    super(
      ghostty.createTerminal(options.cols, options.rows, {
        maxScrollbackLines: scrollbackLines,
        maxScrollbackBytes: scrollbackBytes,
      }),
      options.cols,
      options.rows,
    );
    this.backend = options.backend;
    this.requestedScrollbackBytes = requested;
    this.#scrollbackLines = scrollbackLines;
    this.#scrollbackBytesLimit = scrollbackBytes;
    this.#replySink = options.onReply ?? null;
    this.#eventSink = options.onEvent ?? null;
    this.#onDispose = options.onDispose ?? null;
    this.#render = new AdaptedRenderState(this.terminal);
    try {
      applyTerminalConfig(this.terminal, options.config);
    } catch (error) {
      this.terminal.dispose();
      throw error;
    }
  }

  /** The scrollback byte limit currently in force (at most the requested one). */
  get scrollbackByteLimit(): number {
    return this.#scrollbackBytesLimit;
  }

  /**
   * Applies the share of the global scrollback budget granted to this model.
   * Raising only permits growth; a limit below the bytes already held prunes
   * the oldest history immediately. The grant never exceeds what the
   * configuration requested.
   */
  setScrollbackByteLimit(bytes: number): void {
    this.assertLive();
    const next = clampInteger(
      bytes,
      MIN_SCROLLBACK_BYTES,
      this.requestedScrollbackBytes,
    );
    if (next === this.#scrollbackBytesLimit) return;
    const held = this.terminal.scrollbackPageBytes();
    this.terminal.setScrollbackLimits(next, this.#scrollbackLines);
    this.#scrollbackBytesLimit = next;
    if (this.terminal.scrollbackPageBytes() >= held) return;
    this.#blockMatch = null;
    this.#contentRevision += 1;
    this.scrollPositionValue = null;
    this.#render.invalidate();
    this.#presentation.notify();
  }

  presentationSuppressed(): boolean {
    this.assertLive();
    return this.#presentation.suppressed;
  }

  promptErased(): boolean {
    return this.#presentation.promptErased;
  }

  deferPresentation(): boolean {
    if (!this.presentationSuppressed()) return false;
    this.#presentation.delivered();
    return true;
  }

  releasePresentationResources(): void {
    this.assertLive();
    this.#render.release();
  }

  compactPresentationResources(): void {
    this.assertLive();
    this.#render.compact();
  }

  setColors(
    foreground: number,
    background: number,
    cursor: number,
    palette: readonly number[],
  ): boolean {
    this.assertLive();
    this.terminal.setDefaultColors(foreground, background, cursor);
    this.terminal.setPalette(encodePalette(palette));
    this.#render.invalidate();
    this.#presentation.notify();
    return true;
  }

  write(bytes: Uint8Array): void {
    this.assertLive();
    if (bytes.byteLength === 0) return;

    this.#blockMatch = null;
    this.terminal.write(bytes);
    this.#writeCount += 1;
    this.#contentRevision += 1;
    this.scrollPositionValue = null;
    this.#render.written();
    this.refreshModes();
    this.#presentation.writeStarted();
    try {
      this.#drainReplies();
      this.#drainEvents();
      this.#presentation.observeSynchronizedOutput(
        this.modesValue.synchronizedOutput,
      );
    } finally {
      this.#presentation.writeEnded();
    }
    this.#presentation.notify();
  }

  resize(cols: number, rows: number): void {
    this.assertLive();
    validateDimensions(cols, rows);
    if (cols === this.colsValue && rows === this.rowsValue) return;

    this.terminal.resize(cols, rows);
    this.#blockMatch = null;
    this.colsValue = cols;
    this.rowsValue = rows;
    this.#contentRevision += 1;
    this.scrollPositionValue = null;
    this.#render.invalidate();
    // Ghostty just cleared a redrawable prompt; keep the previous frame until the shell
    // prints it again (or the deadline), instead of presenting it blank.
    this.#presentation.resized(this.modesValue.alternateScreen);
    this.#presentation.notify();
  }

  setPixelSize(widthPx: number, heightPx: number): void {
    this.assertLive();
    if (widthPx <= 0 || heightPx <= 0) return;
    this.terminal.setPixelSize(widthPx, heightPx);
    this.#render.invalidate();
  }

  setSearchQuery(query: string): GhosttySearchStatus {
    this.assertLive();
    this.#searchRevision = -1;
    return this.terminal.setSearchQuery(query);
  }

  clearSearch(): void {
    this.assertLive();
    this.terminal.clearSearch();
  }

  stepSearch(budget?: number): GhosttySearchStatus {
    this.assertLive();
    const status = this.terminal.stepSearch(budget);
    this.#searchRevision = status.complete ? this.#contentRevision : -1;
    return status;
  }

  searchNeedsRefresh(): boolean {
    return this.#searchRevision !== this.#contentRevision;
  }

  selectSearchMatch(direction: "next" | "previous"): GhosttySearchStatus {
    this.assertLive();
    // A write or resize can leave the previous screen's matches visible
    // until the next search step. Do not follow stale buffer positions.
    if (this.searchNeedsRefresh()) {
      const current = this.stepSearch(1);
      if (!current.complete || !current.totalMatches) return current;
    }
    const status = this.terminal.selectSearchMatch(direction);
    this.scrollPositionValue = null;
    this.#render.invalidate();
    this.#presentation.notify();
    return status;
  }

  searchViewportMatches(): readonly GhosttySearchViewportSpan[] {
    this.assertLive();
    const spans = this.terminal.searchViewportMatches();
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
    this.assertLive();
    const damage = this.#render.takeDamage();
    this.#presentation.delivered();
    return damage;
  }

  renderFormat(): GhosttyRenderFormat {
    this.assertLive();
    return this.#render.format;
  }

  consumeGpuFrame(
    options: GhosttyGpuFrameOptions = {},
  ): GhosttyGpuFrame & { readonly memory: WebAssembly.Memory } {
    this.assertLive();
    const state = this.#render.gpuState();
    this.#presentation.delivered();
    return this.#render.takeGpuFrame(state, options);
  }

  viewport(): PackedTerminalViewport {
    this.assertLive();
    return this.#render.viewport();
  }

  renderCells(): TerminalCellReader {
    this.assertLive();
    return this.#render.cells();
  }

  cursor(): TerminalCursor {
    this.assertLive();
    const cursor = this.#render.currentState().cursor;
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
    this.assertLive();
    this.terminal.setCursorOptions(style, blinking);
    this.#render.invalidate();
    this.#presentation.notify();
  }

  grapheme(row: number, column: number): string {
    this.assertLive();
    if (
      row < 0 ||
      row >= this.rowsValue ||
      column < 0 ||
      column >= this.colsValue
    ) {
      return "";
    }
    if (this.#render.format === "gpu") {
      return this.readCellLine(this.viewportOriginLine() + row)[column] ?? "";
    }
    const state = this.#render.renderState();
    return this.terminal.graphemeAt(state, row * state.cols + column);
  }

  /**
   * The cell data link lookups read. Scanning for links lives in the chunk that
   * loads on the first hover with the modifier held, not in this model.
   */
  linkSource(): ViewportLinkSource {
    this.assertLive();
    const state = this.#render.currentState();
    return {
      cols: state.cols,
      rows: state.rows,
      revision: this.#contentRevision,
      origin: this.viewportOriginLine(),
      cellCount: state.cellCount,
      linkIds: state.linkIds,
      rowWrapped: state.rowWrapped,
      hyperlinkAt: (index) => this.terminal.hyperlinkAt(state, index),
      readLines: (first, last) => readBufferLines(this.terminal, first, last),
    };
  }

  scrollBy(lines: number): boolean {
    this.assertLive();
    if (!Number.isFinite(lines) || lines === 0) return false;
    return this.scrollTo(this.scrollPosition().offset - Math.trunc(lines));
  }

  scrollTo(offset: number): boolean {
    const current = this.scrollPosition();
    const next = this.modes().alternateScreen
      ? 0
      : clampInteger(Math.round(offset), 0, current.history);
    if (next === current.offset) return false;

    this.terminal.scrollViewportTo(current.history - next);
    this.#searchRevision = -1;
    this.scrollPositionValue = { offset: next, history: current.history };
    this.#render.invalidate();
    this.#presentation.notify();
    return true;
  }

  scrollToBottom(): boolean {
    return this.scrollTo(0);
  }

  clear(): void {
    this.setSelection(null);
    this.write(clearTerminalBufferSequence(this.cursor()));
  }

  revision(): number {
    this.assertLive();
    return this.#contentRevision;
  }

  blockSearchActive(): boolean {
    return this.#blockMatch !== null;
  }

  setBlockSearchMatch(
    match: { line: number; col: number; len: number } | null,
  ): void {
    this.#blockMatch = match;
    this.#render.addDamage(FULL_DAMAGE);
    this.#presentation.notify();
  }

  setSelection(selection: TerminalBufferSelection | null): void {
    this.assertLive();
    const previous = this.terminal.selection();
    this.terminal.setSelection(selection);
    const origin = this.viewportOriginLine();
    this.#render.addDamage(
      mergeDamage(
        selectionDamage(previous, origin, this.rowsValue),
        selectionDamage(selection, origin, this.rowsValue),
      ),
    );
    this.#presentation.notify();
  }

  subscribeDamage(listener: () => void): () => void {
    this.assertLive();
    return this.#presentation.subscribe(listener);
  }

  setReplySink(sink: ((bytes: Uint8Array) => void) | null): void {
    this.assertLive();
    this.#replySink = sink;
    if (sink) this.#drainReplies();
  }

  diagnostics(): TerminalModelDiagnostics {
    const scrollbar = this.disposed
      ? { total: 0, length: 0 }
      : this.terminal.scrollbar();
    const resources = this.disposed ? null : this.terminal.resourceStats();
    return {
      backend: this.backend,
      cols: this.colsValue,
      rows: this.rowsValue,
      scrollbackLines: Math.max(0, scrollbar.total - scrollbar.length),
      disposed: this.disposed,
      writes: this.#writeCount,
      renderStateUpdates: this.#render.updates,
      bridgeCellCapacity: resources?.cellCapacity ?? 0,
      bridgeRowCapacity: resources?.rowCapacity ?? 0,
      renderStateResets: resources?.renderStateResets ?? 0,
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.#presentation.clearListeners();
    this.#replySink = null;
    this.#eventSink = null;
    this.#render.dispose();
    this.#blockMatch = null;
    this.#presentation.dispose();
    const callback = this.#onDispose;
    this.#onDispose = null;
    try {
      this.terminal.dispose();
    } finally {
      callback?.();
    }
  }

  #drainReplies(): void {
    if (!this.#replySink) return;
    const bytes = this.terminal.drainOutputBytes();
    if (bytes.byteLength > 0) this.#replySink(bytes);
  }

  #drainEvents(): void {
    const events = this.terminal.drainEvents();
    for (const event of events) {
      this.#presentation.observe(event);
      this.#eventSink?.(event);
    }
  }
}
