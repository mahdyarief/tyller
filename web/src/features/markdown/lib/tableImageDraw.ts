import { layoutTable } from "./tableImage";
import type { TableImageData } from "./tableImage";
import { pngSize, TABLE_TOO_LARGE_MESSAGE } from "./mermaidExport";
import { canvasToPngBlob } from "./pngClipboard";

export type TableTheme = {
  background: string;
  headerBackground: string;
  foreground: string;
  border: string;
  fontFamily: string;
};

function cssVar(name: string, fallback: string): string {
  const value = getComputedStyle(document.documentElement)
    .getPropertyValue(name)
    .trim();
  return value || fallback;
}

export function tableTheme(): TableTheme {
  const dark = document.documentElement.classList.contains("dark");
  return {
    background: cssVar("--background", dark ? "#141414" : "#ffffff"),
    headerBackground: cssVar("--muted", dark ? "#1d1d1d" : "#ededed"),
    foreground: cssVar("--foreground", dark ? "#f7f7f7" : "#111111"),
    border: cssVar(
      "--border",
      dark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.12)",
    ),
    fontFamily:
      cssVar("--font-sans", "'Inter Variable', sans-serif") ||
      "'Inter Variable', sans-serif",
  };
}

const FONT_SIZE = 13;
const LINE_HEIGHT = 18;
const PAD_X = 12;
const PAD_Y = 6;

export async function drawTableToPngBlob(
  data: TableImageData,
): Promise<Blob> {
  const theme = tableTheme();
  const measureCanvas = document.createElement("canvas");
  const measureCtx = measureCanvas.getContext("2d");
  if (!measureCtx) throw new Error("Could not create a PNG image");
  const measure = (text: string, bold: boolean) => {
    measureCtx.font = `${bold ? "600" : "400"} ${FONT_SIZE}px ${theme.fontFamily}`;
    return measureCtx.measureText(text).width;
  };
  const layout = layoutTable(data, measure, {
    padX: PAD_X,
    padY: PAD_Y,
    lineHeight: LINE_HEIGHT,
  });
  const size = pngSize({ width: layout.width, height: layout.height });
  if (!size.ok) throw new Error(TABLE_TOO_LARGE_MESSAGE);

  const scale = 2;
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Could not create a PNG image");
  ctx.scale(scale, scale);
  ctx.fillStyle = theme.background;
  ctx.fillRect(0, 0, layout.width, layout.height);
  ctx.font = `400 ${FONT_SIZE}px ${theme.fontFamily}`;
  ctx.textBaseline = "top";

  for (const cell of layout.cells) {
    if (cell.header) {
      ctx.fillStyle = theme.headerBackground;
      ctx.fillRect(cell.x, cell.y, cell.width, cell.height);
    }
    ctx.strokeStyle = theme.border;
    ctx.lineWidth = 1;
    ctx.strokeRect(cell.x + 0.5, cell.y + 0.5, cell.width - 1, cell.height - 1);
    ctx.font = `${cell.header ? "600" : "400"} ${FONT_SIZE}px ${theme.fontFamily}`;
    ctx.fillStyle = theme.foreground;
    cell.lines.forEach((line, index) => {
      const lineWidth = measure(line, cell.header);
      const avail = cell.width - PAD_X * 2;
      let x = cell.x + PAD_X;
      if (cell.align === "center") x = cell.x + PAD_X + (avail - lineWidth) / 2;
      else if (cell.align === "right")
        x = cell.x + cell.width - PAD_X - lineWidth;
      ctx.fillText(line, x, cell.y + PAD_Y + index * LINE_HEIGHT);
    });
  }
  return canvasToPngBlob(canvas);
}