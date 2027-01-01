import type { TerminalModes } from "@/features/terminal/backend/contracts";
import type { TyllerGhosttyTerminal } from "@tyller/ghostty-core/adapted";
import type { KeyEvent } from "@tyller/ghostty-core/protocol";
import {
  bufferSelectionText,
  lastTextColumn,
  readBufferLine,
  wordRange,
} from "./adaptedBufferText";
import {
  clampInteger,
  DEFAULT_MODES,
  modesFromBits,
  type ScrollPosition,
  scrollPositionFromScrollbar,
} from "./adaptedModelHelpers";
import type {
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "./ghosttyTerminalModel";

/**
 * What can be asked of a terminal without changing what it shows: its size, modes, scroll
 * position and text.
 */
export abstract class AdaptedTerminalReader {
  protected readonly terminal: TyllerGhosttyTerminal;
  protected colsValue: number;
  protected rowsValue: number;
  protected modesValue = DEFAULT_MODES;
  /** Null after anything that can move the viewport or the history. */
  protected scrollPositionValue: ScrollPosition | null = null;
  protected disposed = false;
  #modeBitsValue = 0;

  protected constructor(
    terminal: TyllerGhosttyTerminal,
    cols: number,
    rows: number,
  ) {
    this.terminal = terminal;
    this.colsValue = cols;
    this.rowsValue = rows;
  }

  inlineImages() {
    return this.terminal.inlineImages.current;
  }

  isDisposed(): boolean {
    return this.disposed;
  }

  /** Page bytes currently held by the primary screen (history plus active area). */
  scrollbackPageBytes(): number {
    this.assertLive();
    return this.terminal.scrollbackPageBytes();
  }

  get cols(): number {
    this.assertLive();
    return this.colsValue;
  }

  get rows(): number {
    this.assertLive();
    return this.rowsValue;
  }

  scrollPosition(): ScrollPosition {
    this.assertLive();
    this.scrollPositionValue ??= scrollPositionFromScrollbar(
      this.terminal.scrollbar(),
    );
    return this.scrollPositionValue;
  }

  viewportOriginLine(): number {
    // The scrollbar counts rows from the bottom. Hit testing counts from the top.
    const { history, offset } = this.scrollPosition();
    return history - offset;
  }

  bufferLineAtViewportRow(row: number): number {
    return (
      this.viewportOriginLine() +
      clampInteger(row, 0, Math.max(0, this.rowsValue - 1))
    );
  }

  enableSemanticMarkers(enabled: boolean): void {
    this.assertLive();
    this.terminal.enableSemanticMarkers(enabled);
  }

  semanticMarkerColumn(id: number): number | null {
    this.assertLive();
    return this.terminal.semanticMarkerColumn(id);
  }

  semanticMarkerLine(id: number): number | null {
    this.assertLive();
    return this.terminal.semanticMarkerLine(id);
  }

  readTextRange(
    startLine: number,
    endLine: number,
    startCol?: number,
    endCol?: number,
  ): string {
    this.assertLive();
    return this.terminal.readTextRange(startLine, endLine, startCol, endCol);
  }

  readCellLine(line: number): readonly string[] {
    return readBufferLine(this.terminal, this.colsValue, line).cells;
  }

  bufferCursorLine(): number {
    this.assertLive();
    return this.terminal.bufferCursorLine();
  }

  bufferCursorColumn(): number {
    this.assertLive();
    return this.terminal.bufferCursorColumn();
  }

  wordRangeAt(point: TerminalBufferPoint): {
    readonly start: number;
    readonly end: number;
  } {
    this.assertLive();
    const cells = readBufferLine(
      this.terminal,
      this.colsValue,
      point.line,
    ).cells;
    return wordRange(cells, point.column, this.colsValue);
  }

  lineEndColumn(line: number): number {
    this.assertLive();
    return lastTextColumn(
      readBufferLine(this.terminal, this.colsValue, line).cells,
    );
  }

  selectionText(selection: TerminalBufferSelection): string {
    this.assertLive();
    if (this.terminal.selection()) return this.terminal.selectionText();
    return bufferSelectionText(this.terminal, this.colsValue, selection);
  }

  trackedSelection(): TerminalBufferSelection | null {
    this.assertLive();
    return this.terminal.selection();
  }

  encodeKey(event: KeyEvent): Uint8Array {
    this.assertLive();
    return this.terminal.encodeKey(event);
  }

  kittyKeyboardFlags(): number {
    this.assertLive();
    return this.terminal.kittyKeyboardFlags();
  }

  mode(mode: number, isAnsi = false): boolean {
    this.assertLive();
    return this.terminal.mode(mode, isAnsi);
  }

  modes(): TerminalModes {
    this.assertLive();
    this.refreshModes();
    return this.modesValue;
  }

  protected refreshModes(): void {
    const modeBits = this.terminal.modeBits();
    if (modeBits === this.#modeBitsValue) return;
    this.#modeBitsValue = modeBits;
    this.modesValue = modesFromBits(modeBits);
  }

  readText(maxLines: number): string {
    this.assertLive();
    const requestedLines = Math.max(0, Math.floor(maxLines));
    if (requestedLines === 0) return "";

    const scrollbar = this.terminal.scrollbar();
    const totalLines = scrollbar.total;
    const firstLine = Math.max(0, totalLines - requestedLines);
    return this.terminal.readTextRange(firstLine, totalLines - 1).trimEnd();
  }

  protected assertLive(): void {
    if (this.disposed) throw new Error("Ghostty terminal model is disposed");
  }
}
