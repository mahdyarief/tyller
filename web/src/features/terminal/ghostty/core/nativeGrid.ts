import type {
  TerminalCursor,
  TerminalDamage,
  TerminalRowRange,
} from "@/features/terminal/backend/contracts";
import type {
  GhosttyGpuGlyph,
  GhosttySearchStatus,
} from "@/features/terminal/ghostty/ghosttyTerminalModel";

export type Intent = { kind: string; [key: string]: unknown };
export const NO_DAMAGE: TerminalDamage = { kind: "none" };
export const FULL_DAMAGE: TerminalDamage = { kind: "full" };
export const NO_RANGES: readonly TerminalRowRange[] = [];
export const NO_GLYPHS: readonly GhosttyGpuGlyph[] = [];
export const OVERLAY_DAMAGE: TerminalDamage = { kind: "rows", ranges: NO_RANGES };
export const EMPTY_INPUT = new Uint8Array(0);
export const NATIVE_LITTLE_ENDIAN = new Uint8Array(Uint32Array.of(1).buffer)[0] === 1;
// Bit 2 comes from the wire. Share the existing per-row damage byte so a
// spacer survives presentation without adding storage to every native grid.
export const ROW_SPACER_HEAD = 1 << 2;
export const ROW_DIRTY = 1 << 7;
export const EMPTY_CURSOR: TerminalCursor = {
  x: 0,
  y: 0,
  visible: false,
  blinking: false,
  style: "block",
};
export const EMPTY_SEARCH: GhosttySearchStatus = {
  active: false,
  pending: false,
  complete: true,
  generation: 0,
  totalMatches: 0,
  selectedIndex: -1,
};

export class NativeGrid {
  readonly cells: Uint8Array<ArrayBuffer>;
  readonly cellData: DataView<ArrayBuffer>;
  readonly cellWords: Uint32Array<ArrayBuffer>;
  readonly linkIds: Uint32Array<ArrayBuffer>;
  readonly wrapped: Uint8Array<ArrayBuffer>;
  readonly rowState: Uint8Array<ArrayBuffer>;
  // Only grids that receive space extents need this copy metadata.
  spaces: Uint16Array<ArrayBuffer> | null = null;

  constructor(
    readonly size: number,
    readonly rows: number,
  ) {
    const data = new ArrayBuffer(size * 20 + rows * 2);
    this.cells = new Uint8Array(data, 0, size * 16);
    this.cellData = new DataView(data, 0, size * 16);
    this.cellWords = new Uint32Array(data, 0, size * 4);
    this.linkIds = new Uint32Array(data, size * 16, size);
    this.wrapped = new Uint8Array(data, size * 20, rows);
    this.rowState = new Uint8Array(data, size * 20 + rows, rows);
  }
}

export const EMPTY_GRID = new NativeGrid(0, 0);
// One full-width and two split grids can survive a tab switch while still
// letting collection reclaim every hidden grid.
export const spareGrids: WeakRef<NativeGrid>[] = [];

export function takeGrid(size: number, rows: number): NativeGrid {
  for (let index = spareGrids.length - 1; index >= 0; index--) {
    const grid = spareGrids[index].deref();
    if (!grid) spareGrids.splice(index, 1);
    else if (grid.size === size && grid.rows === rows) {
      spareGrids.splice(index, 1);
      grid.rowState.fill(0);
      grid.spaces?.fill(0);
      return grid;
    }
  }
  return new NativeGrid(size, rows);
}

// libghostty strips U+0020 only. Other spaces belong to the copied text.
export function trimAsciiPadding(text: string): string {
  let end = text.length;
  while (text[end - 1] === " ") end--;
  return text.slice(0, end);
}
