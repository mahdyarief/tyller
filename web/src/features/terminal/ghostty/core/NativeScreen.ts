import type { TerminalDamage } from "@/features/terminal/backend/contracts";
import type {
  GhosttyGpuFrame,
  GhosttyGpuGlyph,
  TerminalBufferSelection,
} from "@/features/terminal/ghostty/ghosttyTerminalModel";
import { NO_IMAGES } from "@tyller/ghostty-core/protocol";
import { NativeDamage } from "./NativeDamage";
import { NativeCellView } from "./nativeCells";
import type { NativeFrame } from "./nativeFrame";
import {
  EMPTY_CURSOR,
  EMPTY_GRID,
  NO_GLYPHS,
  ROW_SPACER_HEAD,
  spareGrids,
  takeGrid,
} from "./nativeGrid";
import { copyFrameRows } from "./nativeRows";
import { nativeGrapheme, nativeSelectionText } from "./nativeText";

/** The viewport as the native terminal last sent it: cells, glyphs, links and their damage. */
export class NativeScreen {
  images = NO_IMAGES;
  frame: Pick<
    NativeFrame,
    "rows" | "cols" | "epoch" | "cursor" | "blinkingCells"
  > | null = null;
  readonly damage = new NativeDamage();
  private grid = EMPTY_GRID;
  private readonly glyphs: GhosttyGpuGlyph[] = [];
  private readonly links = new Map<number, string>();
  private glyphStart = 0;
  private soa: NativeCellView | null = null;

  /** False when the frame changes nothing. */
  apply(frame: NativeFrame): boolean {
    const old = this.frame;
    const resized = !old || old.rows !== frame.rows || old.cols !== frame.cols;
    const epochChanged = old?.epoch !== frame.epoch;
    if ((resized || epochChanged) && !frame.full)
      throw new Error("Native terminal requires a full frame after a reset");
    const size = frame.cols * frame.rows;
    if (size > 256 * 1024)
      throw new Error("Native terminal viewport is too large");
    const cursor = frame.cursor;
    const prior = old?.cursor ?? EMPTY_CURSOR;
    if (
      !frame.rowCount &&
      !frame.linksReset &&
      !frame.glyphs.length &&
      !frame.links.length &&
      !frame.metadata &&
      !frame.images &&
      old?.blinkingCells === frame.blinkingCells &&
      cursor.x === prior.x &&
      cursor.y === prior.y &&
      cursor.visible === prior.visible &&
      cursor.blinking === prior.blinking &&
      cursor.style === prior.style &&
      !epochChanged &&
      !resized
    )
      return false;
    if (frame.images || frame.full) this.images = frame.images ?? NO_IMAGES;
    if (frame.full) this.damage.markFull();
    if (epochChanged || frame.glyphs[0]?.id === 1) {
      this.glyphs.length = 0;
      this.glyphStart = 0;
    }
    for (const glyph of frame.glyphs) {
      if (glyph.id !== this.glyphs.length + 1)
        throw new Error("Native terminal glyph ids are out of order");
      this.glyphs.push(glyph);
    }
    if (resized) {
      this.grid = takeGrid(size, frame.rows);
      this.soa = null;
      this.damage.clearRows();
    }
    if (frame.linksReset) {
      this.links.clear();
      this.grid.linkIds.fill(0);
    }
    for (const [id, uri] of frame.links) this.links.set(id, uri);
    if (frame.rowCount)
      copyFrameRows(frame, this.grid, this.glyphs, this.soa, this.damage);
    this.frame = {
      cols: frame.cols,
      rows: frame.rows,
      cursor,
      epoch: frame.epoch,
      blinkingCells: frame.blinkingCells,
    };
    return true;
  }

  takeGpuFrame(cols: number, rows: number, resync: boolean): GhosttyGpuFrame {
    this.soa = null;
    const fullDamage = this.damage.full || resync;
    const dirtyRanges = this.damage.ranges(this.grid, rows, fullDamage);
    const damage = this.damage.take(this.grid, fullDamage, dirtyRanges);
    const firstGlyph = fullDamage ? 0 : this.glyphStart;
    const newGlyphs =
      firstGlyph < this.glyphs.length
        ? this.glyphs.slice(firstGlyph)
        : NO_GLYPHS;
    this.glyphStart = this.glyphs.length;
    return {
      rows,
      cols,
      epoch: this.frame?.epoch ?? 0,
      cells: this.grid.cells,
      blinkingCells: this.frame?.blinkingCells ?? 0,
      fullDamage,
      dirtyRanges,
      damage,
      newGlyphs,
      glyphCount: this.glyphs.length,
    };
  }

  takeDamage(rows: number): TerminalDamage {
    const { full } = this.damage;
    return this.damage.take(
      this.grid,
      full,
      this.damage.ranges(this.grid, rows, full),
    );
  }

  cells(): NativeCellView {
    if (!this.soa) {
      const count = this.grid.cells.length / 16;
      this.soa = new NativeCellView(count);
      this.soa.update(this.grid, this.glyphs, 0, count);
    }
    return this.soa;
  }

  releaseCells(): void {
    this.soa = null;
  }

  /** Drops the frame and hands the grid to the next terminal of the same size. */
  reset(): void {
    this.soa = null;
    this.images = NO_IMAGES;
    this.frame = null;
    if (this.grid !== EMPTY_GRID) {
      if (spareGrids.length === 3) spareGrids.shift();
      spareGrids.push(new WeakRef(this.grid));
    }
    this.grid = EMPTY_GRID;
    this.damage.clearRows();
    this.glyphs.length = 0;
    this.links.clear();
  }

  grapheme(row: number, column: number): string {
    const frame = this.frame;
    if (!frame || row < 0 || row >= frame.rows) return "";
    return nativeGrapheme(this.grid, this.glyphs, frame.cols, row, column);
  }

  readRow(row: number, omitWrapPadding: boolean): readonly string[] {
    if (row < 0 || row >= (this.frame?.rows ?? 0)) return [];
    // The spacer before a wrapped glyph is not part of the preceding word.
    // Link lookup still needs all columns at their original coordinates.
    let length = this.frame?.cols ?? 0;
    if (omitWrapPadding && this.grid.rowState[row] & ROW_SPACER_HEAD) length--;
    return Array.from({ length }, (_, col) => this.grapheme(row, col));
  }

  linkSource(
    origin: number,
    revision: number,
    readLine: (line: number) => readonly string[],
  ) {
    return {
      cols: this.frame?.cols ?? 0,
      rows: this.frame?.rows ?? 0,
      origin,
      revision,
      cellCount: this.grid.linkIds.length,
      linkIds: this.grid.linkIds,
      rowWrapped: this.grid.wrapped,
      hyperlinkAt: (index: number) =>
        this.links.get(this.grid.linkIds[index]) ?? null,
      readLines: (first: number, last: number) => {
        const lines = new Map<number, { cells: readonly string[] }>();
        for (let line = first; line <= last; line++)
          lines.set(line, { cells: readLine(line) });
        return lines;
      },
    };
  }

  selectionText(
    origin: number,
    selection: TerminalBufferSelection,
    requireFullRange: boolean,
  ): string {
    return nativeSelectionText(
      {
        grid: this.grid,
        glyphs: this.glyphs,
        cols: this.frame?.cols ?? 0,
        rows: this.frame?.rows ?? 0,
        origin,
      },
      selection,
      requireFullRange,
    );
  }
}
