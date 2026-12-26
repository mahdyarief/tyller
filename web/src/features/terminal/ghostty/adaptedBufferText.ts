import type { TyllerGhosttyTerminal } from "@tyller/ghostty-core/adapted";
import {
  type BufferLine,
  clampInteger,
  emptyBufferLine,
  normalizeBufferSelection,
  wordCategory,
} from "./adaptedModelHelpers";
import type { TerminalBufferSelection } from "./ghosttyTerminalModel";

export function readBufferLine(
  terminal: TyllerGhosttyTerminal,
  cols: number,
  line: number,
): BufferLine {
  const scrollbar = terminal.scrollbar();
  if (scrollbar.total === 0) return emptyBufferLine(cols);
  const safeLine = clampInteger(line, 0, scrollbar.total - 1);
  return (
    readBufferLines(terminal, safeLine, safeLine).get(safeLine) ??
    emptyBufferLine(cols)
  );
}

export function readBufferLines(
  terminal: TyllerGhosttyTerminal,
  firstLine: number,
  lastLine: number,
): Map<number, BufferLine> {
  const result = new Map<number, BufferLine>();
  const total = terminal.scrollbar().total;
  if (total === 0 || lastLine < firstLine) return result;

  const first = clampInteger(firstLine, 0, total - 1);
  const last = clampInteger(lastLine, first, total - 1);
  // Decoded straight from the screen: the viewport, the render state and
  // pending damage are untouched, and no presentation buffers are rebuilt.
  const lines = terminal.readLines(first, last);
  for (let index = 0; index < lines.length; index += 1) {
    result.set(first + index, lines[index]);
  }
  return result;
}

export function wordRange(
  cells: readonly string[],
  at: number,
  cols: number,
): { readonly start: number; readonly end: number } {
  const column = clampInteger(at, 0, cols - 1);
  const category = wordCategory(cells[column] ?? "");
  let start = column;
  let end = column;
  while (start > 0 && wordCategory(cells[start - 1] ?? "") === category) {
    start -= 1;
  }
  while (end + 1 < cols && wordCategory(cells[end + 1] ?? "") === category) {
    end += 1;
  }
  return { start, end };
}

/** The last column that shows something, or 0 on an empty line. */
export function lastTextColumn(cells: readonly string[]): number {
  for (let column = cells.length - 1; column >= 0; column -= 1) {
    if (cells[column].trim() !== "") return column;
  }
  return 0;
}

/** The text of a selection the terminal itself does not track. */
export function bufferSelectionText(
  terminal: TyllerGhosttyTerminal,
  cols: number,
  selection: TerminalBufferSelection,
): string {
  const normalized = normalizeBufferSelection(selection);
  const snapshots = readBufferLines(
    terminal,
    normalized.start.line,
    normalized.end.line,
  );
  const lines: string[] = [];

  for (
    let line = normalized.start.line;
    line <= normalized.end.line;
    line += 1
  ) {
    const snapshot = snapshots.get(line) ?? emptyBufferLine(cols);
    const startColumn = selection.rectangular
      ? normalized.left
      : line === normalized.start.line
        ? normalized.start.column
        : 0;
    const endColumn = selection.rectangular
      ? normalized.right
      : line === normalized.end.line
        ? normalized.end.column
        : cols - 1;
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
