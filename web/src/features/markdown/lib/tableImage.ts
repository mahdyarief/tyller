/**
 * Pure layout for drawing a table onto a canvas as PNG. Measuring text is
 * the caller's job (a canvas context in the app, a fake in tests), so the
 * layout can be tested without a DOM. Drawing lives in `tableImageDraw.ts`.
 *
 * Inline formatting (bold, code, links) becomes plain text: the cell text
 * arrives already flattened by Streamdown's `extractTableDataFromElement`.
 */

export type CellAlign = "left" | "center" | "right";

export type TableImageData = {
  headers: string[];
  rows: string[][];
  /** Per-column alignment, from the header cell; shorter means left. */
  aligns?: CellAlign[];
};

/** Text width in CSS pixels, for the font the drawing will use. */
export type MeasureText = (text: string, bold: boolean) => number;

export type LayoutOptions = {
  /** Raster scale; the layout itself stays in CSS pixels. */
  scale?: number;
  /** Widest a column may grow, in CSS pixels. Longer text wraps. */
  maxColumnWidth?: number;
  /** Cell padding on each side, in CSS pixels. */
  padX?: number;
  /** Space above and below each text line, in CSS pixels. */
  padY?: number;
  /** Height of one text line, in CSS pixels. */
  lineHeight?: number;
};

export type LayoutCell = {
  text: string;
  header: boolean;
  align: CellAlign;
  /** Wrapped lines, already broken to fit the column. */
  lines: string[];
  x: number;
  y: number;
  width: number;
  height: number;
};

export type TableLayout = {
  /** CSS-pixel size of the whole table image. */
  width: number;
  height: number;
  columnWidths: number[];
  cells: LayoutCell[];
};

export const TABLE_MAX_COLUMN_WIDTH = 480;

/** Splits text into lines that fit `maxWidth`, breaking on spaces. A single
 * word longer than the line stays whole (it overflows rather than splits). */
export function wrapText(
  text: string,
  maxWidth: number,
  measure: (line: string) => number,
): string[] {
  const paragraphs = text.split("\n");
  const lines: string[] = [];
  for (const paragraph of paragraphs) {
    const words = paragraph.split(/ +/).filter((word) => word.length > 0);
    if (words.length === 0) {
      lines.push("");
      continue;
    }
    let current = words[0];
    for (const word of words.slice(1)) {
      const candidate = `${current} ${word}`;
      if (measure(candidate) <= maxWidth) {
        current = candidate;
      } else {
        lines.push(current);
        current = word;
      }
    }
    lines.push(current);
  }
  return lines.length > 0 ? lines : [""];
}

/**
 * Lays out every cell: column widths from the widest unwrapped cell (capped,
 * with the text wrapped inside the cap), then wrapped lines and heights.
 */
export function layoutTable(
  data: TableImageData,
  measureText: MeasureText,
  options: LayoutOptions = {},
): TableLayout {
  const maxColumnWidth = options.maxColumnWidth ?? TABLE_MAX_COLUMN_WIDTH;
  const padX = options.padX ?? 12;
  const padY = options.padY ?? 6;
  const lineHeight = options.lineHeight ?? 18;
  const columnCount = Math.max(
    data.headers.length,
    ...data.rows.map((row) => row.length),
    0,
  );
  const aligns: CellAlign[] = Array.from({ length: columnCount }, (_v, i) =>
    data.aligns?.[i] === "center" || data.aligns?.[i] === "right"
      ? data.aligns[i]
      : "left",
  );

  const columnWidths: number[] = [];
  for (let col = 0; col < columnCount; col += 1) {
    let widest = measureText(data.headers[col] ?? "", true);
    for (const row of data.rows) {
      widest = Math.max(widest, measureText(row[col] ?? "", false));
    }
    columnWidths.push(Math.min(maxColumnWidth, widest) + padX * 2);
  }

  const cells: LayoutCell[] = [];
  let y = 0;
  const allRows: { texts: string[]; header: boolean }[] = [
    { texts: data.headers, header: true },
    ...data.rows.map((texts) => ({ texts, header: false })),
  ];
  for (const row of allRows) {
    const wrapped = Array.from({ length: columnCount }, (_v, col) =>
      wrapText(row.texts[col] ?? "", columnWidths[col] - padX * 2, (line) =>
        measureText(line, row.header),
      ),
    );
    const lineCount = Math.max(1, ...wrapped.map((lines) => lines.length));
    const height = lineCount * lineHeight + padY * 2;
    let x = 0;
    for (let col = 0; col < columnCount; col += 1) {
      cells.push({
        text: row.texts[col] ?? "",
        header: row.header,
        align: aligns[col],
        lines: wrapped[col],
        x,
        y,
        width: columnWidths[col],
        height,
      });
      x += columnWidths[col];
    }
    y += height;
  }

  return {
    width: columnWidths.reduce((sum, width) => sum + width, 0),
    height: y,
    columnWidths,
    cells,
  };
}
