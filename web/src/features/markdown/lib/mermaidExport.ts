/**
 * Pure decisions for copying or downloading a Mermaid diagram. Kept free of
 * the DOM so they can be tested; rasterizing and clipboard calls live in
 * `mermaidCopy.ts`.
 */

export type Size = { width: number; height: number };

/** A canvas costs width × height × 4 bytes; refuse past this, as WebKit
 * fails silently on huge canvases. */
export const PNG_CANVAS_LIMIT_BYTES = 64 * 1024 * 1024;

export const DIAGRAM_TOO_LARGE_MESSAGE =
  "Diagram too large for PNG, copy SVG instead";

export const TABLE_TOO_LARGE_MESSAGE =
  "Table too large for PNG, copy CSV or Markdown instead";

export type PngSizeResult =
  | { ok: true; width: number; height: number }
  | { ok: false; reason: "too-large" };

/**
 * The size of a raster at `scale`, or a refusal when the canvas it needs
 * would pass `limitBytes`. A missing or non-positive size is refused too:
 * there is nothing to draw.
 */
export function pngSize(
  natural: Size | null | undefined,
  scale = 2,
  limitBytes = PNG_CANVAS_LIMIT_BYTES,
): PngSizeResult {
  if (!natural || !(natural.width > 0) || !(natural.height > 0)) {
    return { ok: false, reason: "too-large" };
  }
  const width = Math.round(natural.width * scale);
  const height = Math.round(natural.height * scale);
  if (width * height * 4 > limitBytes) {
    return { ok: false, reason: "too-large" };
  }
  return { ok: true, width, height };
}

/**
 * Makes rendered SVG markup self-contained for other programs: adds the
 * `xmlns` declaration when Mermaid left it out, and changes nothing else
 * (its inline `<style>` stays, so the copy looks like the preview).
 */
export function standaloneSvg(svg: string): string {
  const open = /<svg\b[^>]*>/i.exec(svg);
  if (!open) return svg;
  if (/\bxmlns\s*=/i.test(open[0])) return svg;
  const at = open.index + "<svg".length;
  return `${svg.slice(0, at)} xmlns="http://www.w3.org/2000/svg"${svg.slice(at)}`;
}
