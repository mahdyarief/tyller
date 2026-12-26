import type {
  TerminalDamage,
  TerminalRowRange,
} from "@/features/terminal/backend/contracts";
import {
  FULL_DAMAGE,
  type NativeGrid,
  NO_DAMAGE,
  NO_RANGES,
  OVERLAY_DAMAGE,
  ROW_DIRTY,
} from "./nativeGrid";

/** What changed since the renderer last took a frame. The per-row bits live in the grid. */
export class NativeDamage {
  private firstDirty = Infinity;
  private lastDirty = -1;
  private everything = true;
  private overlay = true;

  get full(): boolean {
    return this.everything;
  }

  markFull(): void {
    this.everything = true;
  }

  /** Something drawn over the cells changed, not the cells. */
  markOverlay(): void {
    this.overlay = true;
  }

  markRow(row: number): void {
    this.firstDirty = Math.min(this.firstDirty, row);
    this.lastDirty = Math.max(this.lastDirty, row);
  }

  clearRows(): void {
    this.firstDirty = Infinity;
    this.lastDirty = -1;
  }

  ranges(
    grid: NativeGrid,
    rows: number,
    full: boolean,
  ): readonly TerminalRowRange[] {
    if (full) return [{ start: 0, end: rows - 1 }];
    if (this.firstDirty > this.lastDirty) return NO_RANGES;
    const ranges: { start: number; end: number }[] = [];
    for (let row = this.firstDirty; row <= this.lastDirty; row++) {
      if (!(grid.rowState[row] & ROW_DIRTY)) continue;
      const previous = ranges[ranges.length - 1];
      if (previous && previous.end + 1 === row) previous.end = row;
      else ranges.push({ start: row, end: row });
    }
    return ranges;
  }

  take(
    grid: NativeGrid,
    full: boolean,
    ranges: readonly TerminalRowRange[],
  ): TerminalDamage {
    this.everything = false;
    for (let row = this.firstDirty; row <= this.lastDirty; row++)
      grid.rowState[row] &= ~ROW_DIRTY;
    this.clearRows();
    const damage = full
      ? FULL_DAMAGE
      : ranges.length
        ? { kind: "rows" as const, ranges }
        : this.overlay
          ? OVERLAY_DAMAGE
          : NO_DAMAGE;
    this.overlay = false;
    return damage;
  }
}
