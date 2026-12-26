import type { GhosttyGpuGlyph } from "@/features/terminal/ghostty/ghosttyTerminalModel";
import type { NativeCellView } from "./nativeCells";
import type { NativeDamage } from "./NativeDamage";
import { type NativeFrame, ROW_SPACE_BOUNDS } from "./nativeFrame";
import {
  NATIVE_LITTLE_ENDIAN,
  type NativeGrid,
  ROW_DIRTY,
  ROW_SPACER_HEAD,
} from "./nativeGrid";

/** Copies the rows a frame carries into the grid and marks them dirty. */
export function copyFrameRows(
  frame: NativeFrame,
  grid: NativeGrid,
  glyphs: readonly GhosttyGpuGlyph[],
  soa: NativeCellView | null,
  damage: NativeDamage,
): void {
  const { bytes, data, rowCount } = frame;
  const rowBytes = frame.cols * 16;
  let offset = frame.rowOffset;
  // A few bulk copies are faster for small deltas. Many-row frames copy
  // words directly to keep the number of transient row views bounded.
  const bulk = rowCount <= 4;
  const { cells, cellWords, linkIds, wrapped, rowState } = grid;
  for (let row = 0; row < rowCount; row++) {
    const index = data.getUint16(offset, true);
    const start = index * frame.cols;
    const flags = data.getUint16(offset + 2, true);
    wrapped[index] = flags & 1;
    rowState[index] = ROW_DIRTY | (flags & ROW_SPACER_HEAD);
    offset += 8;
    const end = offset + rowBytes;
    if (bulk) {
      cells.set(bytes.subarray(offset, end), start * 16);
      offset = end;
    } else {
      let word = start * 4;
      for (; offset < end; offset += 16, word += 4) {
        cellWords[word] = data.getUint32(offset, NATIVE_LITTLE_ENDIAN);
        cellWords[word + 1] = data.getUint32(offset + 4, NATIVE_LITTLE_ENDIAN);
        cellWords[word + 2] = data.getUint32(offset + 8, NATIVE_LITTLE_ENDIAN);
        cellWords[word + 3] = data.getUint32(offset + 12, NATIVE_LITTLE_ENDIAN);
      }
    }
    linkIds.fill(0, start, start + frame.cols);
    const linkCount = data.getUint16(offset, true);
    offset += 2;
    for (let link = 0; link < linkCount; link++) {
      const column = data.getUint16(offset, true);
      linkIds[start + column] = data.getUint32(offset + 2, true);
      offset += 6;
    }
    if (flags & ROW_SPACE_BOUNDS) {
      grid.spaces ??= new Uint16Array(frame.rows * 2);
      const spaces = grid.spaces;
      spaces[index * 2] = data.getUint16(offset, true);
      spaces[index * 2 + 1] = data.getUint16(offset + 2, true);
      offset += 4;
    } else if (grid.spaces) {
      grid.spaces[index * 2] = 0;
      grid.spaces[index * 2 + 1] = 0;
    }
    damage.markRow(index);
    soa?.update(grid, glyphs, start, frame.cols);
  }
}
