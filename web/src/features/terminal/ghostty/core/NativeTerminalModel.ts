import type {
  TerminalCursor,
  TerminalDamage,
} from "@/features/terminal/backend/contracts";
import type {
  GhosttyGpuFrame,
  GhosttyGpuFrameOptions,
  GhosttyRenderFormat,
  GhosttySearchStatus,
  GhosttyTerminalModelApi,
  GhosttyTerminalModelOptions,
  TerminalBufferPoint,
  TerminalBufferSelection,
} from "@/features/terminal/ghostty/ghosttyTerminalModel";
import type { NativeInput } from "@/features/terminal/ghostty/input/nativeInput";
import { NativeScreen } from "./NativeScreen";
import { NativeSearch } from "./NativeSearch";
import type { NativeCellView } from "./nativeCells";
import type { NativeFrame, NativeFrameMetadata } from "./nativeFrame";
import { EMPTY_CURSOR, EMPTY_INPUT, type Intent } from "./nativeGrid";

export class NativeTerminalModel implements GhosttyTerminalModelApi {
  readonly backend;
  cols: number;
  rows: number;

  private readonly listeners = new Set<() => void>();
  private readonly screen = new NativeScreen();
  private metadata: NativeFrameMetadata | null = null;
  private format: GhosttyRenderFormat = "gpu";
  private contentRevision = 0;
  private disposed = false;
  private paneVisible = true;
  private awaitingReset = false;
  private selection: TerminalBufferSelection | null = null;
  private selectionSeq = 0;
  private lastEventSeq = 0;
  private fittedSize: [number, number, number, number] | null = null;
  private readonly search: NativeSearch;

  constructor(
    private readonly options: GhosttyTerminalModelOptions,
    private readonly send: (intent: Intent) => boolean,
    private readonly read: (intent: Intent) => Promise<string | null>,
    readonly nativeInput: (input: NativeInput) => boolean,
    private readonly resizePty: (
      cols: number,
      rows: number,
      width: number,
      height: number,
    ) => void,
  ) {
    this.backend = options.backend;
    this.search = new NativeSearch(send);
    this.cols = options.cols;
    this.rows = options.rows;
    const limit = options.config?.scrollbackLimit;
    if (limit !== undefined)
      this.send({ kind: "scrollback", lines: Math.max(0, Math.floor(limit)) });
  }

  apply(frame: NativeFrame): void {
    if (this.disposed) return;
    if (!this.paneVisible || this.awaitingReset) {
      this.applyMetadata(frame.metadata);
      return;
    }
    if (!this.screen.apply(frame)) return;
    this.applyMetadata(frame.metadata);
    if (frame.rowCount || frame.linksReset) this.contentRevision++;
    for (const listener of this.listeners) listener();
  }

  private applyMetadata(metadata: NativeFrameMetadata | null): void {
    if (metadata) {
      this.metadata = {
        ...metadata,
        events: undefined,
        searchMatches:
          this.paneVisible && !this.awaitingReset
            ? metadata.searchMatches
            : undefined,
      };
      if (
        metadata.selection !== undefined &&
        (metadata.selectionSeq ?? 0) >= this.selectionSeq
      )
        this.selection = metadata.selection;
      this.search.received(metadata.search?.generation ?? 0);
    }
    const events = metadata?.events;
    const eventStart = metadata?.eventStart;
    if (events) {
      for (const [index, event] of events.entries()) {
        if (eventStart !== undefined) {
          const seq = eventStart + index;
          if (seq <= this.lastEventSeq) continue;
          this.lastEventSeq = seq;
        }
        this.options.onEvent?.(event);
      }
    }
  }

  setPaneVisible(visible: boolean): boolean {
    if (visible === this.paneVisible) return false;
    this.paneVisible = visible;
    if (!visible) this.resetPresentation();
    return true;
  }

  write(_bytes: Uint8Array): void {}
  resize(cols: number, rows: number): void {
    this.cols = cols;
    this.rows = rows;
  }

  renderFormat(): GhosttyRenderFormat {
    return this.format;
  }
  consumeGpuFrame(options: GhosttyGpuFrameOptions = {}): GhosttyGpuFrame {
    this.format = "gpu";
    return this.screen.takeGpuFrame(
      this.cols,
      this.rows,
      options.resync === true,
    );
  }

  inlineImages() {
    return this.screen.images;
  }

  consumeDamage(): TerminalDamage {
    this.format = "soa";
    return this.screen.takeDamage(this.rows);
  }

  viewport() {
    const view = this.renderCells();
    return {
      bytes: view.packed(),
      cellCount: view.length,
      cellStride: 16,
      cols: this.cols,
      rows: this.rows,
    };
  }

  renderCells(): NativeCellView {
    this.format = "soa";
    return this.screen.cells();
  }

  cursor(): TerminalCursor {
    return this.screen.frame?.cursor ?? EMPTY_CURSOR;
  }

  modes() {
    return {
      alternateScreen: this.mode(47) || this.mode(1047) || this.mode(1049),
      bracketedPaste: this.mode(2004),
      focusReporting: this.mode(1004),
      mouseTracking: [9, 1000, 1002, 1003].some((mode) => this.mode(mode)),
      synchronizedOutput: this.mode(2026),
    };
  }
  mode(mode: number, ansi = false): boolean {
    return (
      (ansi ? this.metadata?.ansiModes : this.metadata?.modes)?.includes(
        mode,
      ) ?? false
    );
  }
  kittyKeyboardFlags(): number {
    return this.metadata?.kittyFlags ?? 0;
  }
  presentationSuppressed(): boolean {
    return this.deferPresentation();
  }
  deferPresentation(): boolean {
    return (
      this.screen.frame?.cols !== this.cols ||
      this.screen.frame?.rows !== this.rows
    );
  }

  releasePresentationResources(): void {
    this.screen.releaseCells();
  }
  resetPresentation(): void {
    this.awaitingReset = !this.paneVisible;
    this.screen.reset();
    if (this.metadata) delete this.metadata.searchMatches;
  }
  compactPresentationResources(): void {
    this.screen.releaseCells();
  }
  setColors(): boolean {
    return false;
  }
  setPixelSize(widthPx: number, heightPx: number): void {
    const size = [
      this.cols,
      this.rows,
      Math.min(65535, widthPx),
      Math.min(65535, heightPx),
    ] as const;
    if (this.fittedSize?.every((value, index) => value === size[index])) return;
    this.fittedSize = [...size];
    this.resizePty(...size);
  }
  setCursorOptions(style: TerminalCursor["style"], blinking: boolean): void {
    this.send({ kind: "cursor", style, blinking });
  }
  setSearchQuery(query: string): GhosttySearchStatus {
    this.search.setQuery(query);
    return this.stepSearch();
  }
  clearSearch(): void {
    this.setSearchQuery("");
  }
  stepSearch(): GhosttySearchStatus {
    return this.search.status(this.metadata?.search);
  }
  selectSearchMatch(direction: "next" | "previous"): GhosttySearchStatus {
    this.send({ kind: "searchSelect", direction });
    return this.stepSearch();
  }
  searchViewportMatches() {
    return this.search.viewportMatches(
      this.metadata,
      this.viewportOriginLine(),
      this.rows,
    );
  }
  blockSearchActive(): boolean {
    return this.search.blockMatch !== null;
  }
  setBlockSearchMatch(
    match: { line: number; col: number; len: number } | null,
  ): void {
    this.search.blockMatch = match;
    this.screen.damage.markOverlay();
    for (const listener of this.listeners) listener();
  }
  scrollPosition() {
    return {
      offset: this.metadata?.offset ?? 0,
      history: this.metadata?.history ?? 0,
    };
  }
  scrollBy(lines: number): boolean {
    lines = Math.trunc(lines);
    if (!Number.isFinite(lines) || lines === 0 || this.modes().alternateScreen)
      return false;
    this.send({ kind: "scrollBy", lines });
    return true;
  }
  scrollTo(offset: number): boolean {
    if (!Number.isFinite(offset)) return false;
    const current = this.scrollPosition();
    const next = this.modes().alternateScreen
      ? 0
      : Math.max(0, Math.min(current.history, Math.round(offset)));
    if (current.offset === next) return false;
    this.send({ kind: "scrollTo", offset: next });
    return true;
  }
  scrollToBottom(): boolean {
    return this.scrollTo(0);
  }
  clear(): void {
    this.send({ kind: "clear" });
  }
  revision(): number {
    return this.contentRevision;
  }
  viewportOriginLine(): number {
    return this.metadata?.origin ?? 0;
  }
  bufferLineAtViewportRow(row: number): number {
    return this.viewportOriginLine() + row;
  }

  grapheme(row: number, column: number): string {
    return this.screen.grapheme(row, column);
  }
  readCellLine(line: number, omitWrapPadding = false): readonly string[] {
    return this.screen.readRow(
      line - this.viewportOriginLine(),
      omitWrapPadding,
    );
  }
  readText(maxLines: number): string {
    const rows = this.screen.frame?.rows ?? 0;
    const origin = this.viewportOriginLine();
    const lines: string[] = [];
    for (let row = Math.max(0, rows - maxLines); row < rows; row++)
      lines.push(
        this.readCellLine(origin + row)
          .join("")
          .trimEnd(),
      );
    return lines.join("\n");
  }
  async readTextAsync(maxLines: number): Promise<string> {
    const lines = Math.max(1, Math.min(300, Math.trunc(maxLines)));
    return (await this.read({ kind: "tail", lines })) ?? this.readText(lines);
  }

  linkSource() {
    return this.screen.linkSource(
      this.viewportOriginLine(),
      this.revision(),
      (line) => this.readCellLine(line),
    );
  }

  wordRangeAt(point: TerminalBufferPoint): { start: number; end: number } {
    const cells = this.readCellLine(point.line);
    const whitespace = (cell: string | undefined) => !cell?.trim();
    const space = whitespace(cells[point.column]);
    let start = point.column;
    let end = point.column;
    while (start > 0 && whitespace(cells[start - 1]) === space) start--;
    while (end + 1 < cells.length && whitespace(cells[end + 1]) === space)
      end++;
    return { start, end };
  }
  lineEndColumn(line: number): number {
    const cells = this.readCellLine(line);
    for (let col = cells.length - 1; col >= 0; col--)
      if (cells[col].trim() !== "") return col;
    return 0;
  }
  readTextRange(
    startLine: number,
    endLine: number,
    startCol = 0,
    endCol = this.cols - 1,
  ): string {
    return this.selectionText({
      anchor: { line: startLine, column: startCol },
      focus: { line: endLine, column: endCol },
      rectangular: false,
    });
  }
  selectionText(
    selection: TerminalBufferSelection,
    requireFullRange = false,
  ): string {
    return this.screen.selectionText(
      this.viewportOriginLine(),
      selection,
      requireFullRange,
    );
  }
  async selectionTextAsync(
    selection: TerminalBufferSelection,
  ): Promise<string> {
    const revision = this.contentRevision;
    const origin = this.viewportOriginLine();
    const text = await this.read({ kind: "text", ...selection });
    if (text !== null) return text;
    // A resize can change the grid before its replacement frame arrives.
    if (
      this.screen.frame?.cols !== this.cols ||
      this.screen.frame.rows !== this.rows ||
      revision !== this.contentRevision ||
      origin !== this.viewportOriginLine()
    )
      return "";
    return this.selectionText(selection, true);
  }
  async readCellLinesAsync(
    first: number,
    last: number,
  ): Promise<readonly (readonly string[])[]> {
    const result = await this.read({ kind: "lines", first, last });
    return result ? (JSON.parse(result) as string[][]) : [];
  }
  readBlockTextAsync(
    startMarker: number,
    endMarker: number | null,
  ): Promise<string | null> {
    return this.read({ kind: "markerText", startMarker, endMarker });
  }
  enableSemanticMarkers(enabled: boolean): void {
    this.send({ kind: "markers", enabled });
  }
  semanticMarkerLine(id: number): number | null {
    return (
      this.metadata?.markers?.find((marker) => marker.id === id)?.line ?? null
    );
  }
  semanticMarkerColumn(id: number): number | null {
    return (
      this.metadata?.markers?.find((marker) => marker.id === id)?.column ?? null
    );
  }
  bufferCursorLine(): number {
    return (
      this.metadata?.cursorLine ?? this.bufferLineAtViewportRow(this.cursor().y)
    );
  }
  bufferCursorColumn(): number {
    return this.metadata?.cursorColumn ?? this.cursor().x;
  }
  setSelection(selection: TerminalBufferSelection | null): void {
    const seq = this.selectionSeq + 1;
    if (this.send({ kind: "selection", selection, seq })) {
      this.selection = selection;
      this.selectionSeq = seq;
    }
  }
  trackedSelection(): TerminalBufferSelection | null {
    return this.selection;
  }
  encodeKey(): Uint8Array {
    return EMPTY_INPUT;
  }
  setReplySink(): void {}

  subscribeDamage(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }
  diagnostics() {
    return {
      backend: this.backend,
      cols: this.cols,
      rows: this.rows,
      disposed: this.disposed,
      scrollbackLines: this.scrollPosition().history,
    };
  }
  isDisposed(): boolean {
    return this.disposed;
  }
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.resetPresentation();
    this.listeners.clear();
    this.metadata = null;
  }
}
