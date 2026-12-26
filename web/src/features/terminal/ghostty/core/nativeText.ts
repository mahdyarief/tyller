import type {
  GhosttyGpuGlyph,
  TerminalBufferSelection,
} from "@/features/terminal/ghostty/ghosttyTerminalModel";
import {
  type NativeGrid,
  ROW_SPACER_HEAD,
  trimAsciiPadding,
} from "./nativeGrid";

/** The text of one cell in a row of the grid: "" for the tail of a wide glyph or a spacer. */
export function nativeGrapheme(
  grid: NativeGrid,
  glyphs: readonly GhosttyGpuGlyph[],
  cols: number,
  row: number,
  column: number,
): string {
  if (column < 0 || column >= cols) return "";
  if (column === cols - 1 && grid.rowState[row] & ROW_SPACER_HEAD) return "";
  const index = row * cols + column;
  const glyph = grid.cellData.getUint32(index * 16, true) & 0x00ff_ffff;
  if (glyph !== 0) return glyphs[glyph - 1]?.text ?? "";
  return column > 0 && wideGlyphAt(grid, index - 1) ? "" : " ";
}

function wideGlyphAt(grid: NativeGrid, index: number): boolean {
  return (grid.cellData.getUint32(index * 16, true) & 0x4000_0000) !== 0;
}

/** The selected text the viewport holds; "" when `requireFullRange` and part is outside it. */
export function nativeSelectionText(
  viewport: {
    readonly grid: NativeGrid;
    readonly glyphs: readonly GhosttyGpuGlyph[];
    readonly cols: number;
    readonly rows: number;
    readonly origin: number;
  },
  selection: TerminalBufferSelection,
  requireFullRange: boolean,
): string {
  const { grid, glyphs, cols, rows, origin } = viewport;
  let { anchor, focus } = selection;
  if (
    anchor.line > focus.line ||
    (anchor.line === focus.line && anchor.column > focus.column)
  )
    [anchor, focus] = [focus, anchor];
  const parts: string[] = [];
  let logicalRow = 0;
  const start = Math.max(anchor.line, origin);
  let end = Math.min(focus.line, origin + rows - 1);
  // After shell exit only the viewport survives. Copy only complete selections.
  if (
    requireFullRange &&
    (start !== anchor.line ||
      end !== focus.line ||
      Math.min(anchor.column, focus.column) < 0 ||
      Math.max(anchor.column, focus.column) >= cols)
  )
    return "";
  // Ending on a spacer selects the wide glyph on the following row.
  // Include that row in normal formatting, even if the spacer row was blank.
  const lastRow = end - origin;
  if (
    !selection.rectangular &&
    end === focus.line &&
    focus.column === cols - 1 &&
    grid.rowState[lastRow] & ROW_SPACER_HEAD
  ) {
    if (
      lastRow + 1 < rows &&
      grid.wrapped[lastRow + 1] &&
      wideGlyphAt(grid, (lastRow + 1) * cols) &&
      nativeGrapheme(grid, glyphs, cols, lastRow + 1, 0)
    ) {
      end++;
      focus = { line: end, column: 0 };
    } else if (requireFullRange) return "";
  }
  for (let line = start; line <= end; line++) {
    const first = selection.rectangular
      ? Math.min(anchor.column, focus.column)
      : line === anchor.line
        ? anchor.column
        : 0;
    const last = selection.rectangular
      ? Math.max(anchor.column, focus.column)
      : line === focus.line
        ? focus.column
        : cols - 1;
    const row = line - origin;
    // Starting on a spacer skips straight to the next physical row.
    if (
      !selection.rectangular &&
      first === cols - 1 &&
      grid.rowState[row] & ROW_SPACER_HEAD
    )
      continue;
    // Starting on the trailing cell still selects the complete glyph.
    const from =
      first > 0 && first < cols && wideGlyphAt(grid, row * cols + first - 1)
        ? first - 1
        : first;
    // Only scan the selected cells. A typed ASCII space and an unused
    // cell paint the same, but only the former keeps a final blank line.
    let text = "";
    const spaces = grid.spaces;
    let hasText =
      spaces !== null && from < spaces[row * 2 + 1] && last >= spaces[row * 2];
    for (let col = Math.max(0, from); col <= last && col < cols; col++) {
      const glyph = nativeGrapheme(grid, glyphs, cols, row, col);
      if (!glyph) continue;
      text += glyph;
      if (glyph !== " ") hasText = true;
    }
    if (selection.rectangular) {
      parts.push(text);
    } else if (hasText) {
      // Join soft wraps before trimming. Keep gaps between lines, but
      // don't append a newline for unused cells below the last text.
      parts[logicalRow] = (parts[logicalRow] ?? "") + text;
      if (!grid.wrapped[row + 1]) logicalRow++;
    } else {
      logicalRow++;
    }
  }
  return parts.map(trimAsciiPadding).join("\n");
}
