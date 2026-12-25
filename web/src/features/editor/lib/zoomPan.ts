/**
 * Zoom for a picture-like preview (an image, an SVG, a Mermaid diagram):
 * pure decisions, kept out of the hook so they can be tested.
 */

export type Size = { width: number; height: number };

export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 8;
/** One button press or keyboard step: four steps double the size. */
const STEP = 2 ** 0.25;

export function clampZoom(zoom: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
}

/** The scale that shows all of `natural` inside `box`, never enlarging it. */
export function fitScale(box: Size, natural: Size | null): number {
  if (!natural?.width || !natural.height || box.width <= 0 || box.height <= 0) {
    return 1;
  }
  return Math.min(1, box.width / natural.width, box.height / natural.height);
}

export function stepZoom(zoom: number, direction: 1 | -1): number {
  return clampZoom(direction > 0 ? zoom * STEP : zoom / STEP);
}

/**
 * A wheel's zoom: Ctrl+wheel and a trackpad pinch both arrive this way. A
 * mouse notch (~100 px) is capped to about 1.35×; a pinch sends many small
 * deltas and zooms smoothly.
 */
export function wheelZoom(zoom: number, deltaY: number): number {
  const delta = Math.max(-50, Math.min(50, deltaY));
  return clampZoom(zoom * Math.exp(-delta * 0.006));
}

/**
 * A rendered SVG's size from its viewBox, else its width and height
 * attributes; Mermaid sets `width="100%"` and a viewBox.
 */
export function svgNaturalSize(svg: string): Size | null {
  const open = /<svg\b[^>]*>/i.exec(svg)?.[0];
  if (!open) return null;
  const box = /\bviewBox\s*=\s*["']([^"']+)["']/i.exec(open)?.[1];
  if (box) {
    const [, , width, height] = box
      .trim()
      .split(/[\s,]+/)
      .map(Number);
    if (width > 0 && height > 0) return { width, height };
  }
  const attr = (name: string) => {
    const value = new RegExp(
      // A space before the name, so `stroke-width` is not read as `width`.
      `\\s${name}\\s*=\\s*["']([\\d.]+)(px)?["']`,
      "i",
    ).exec(open)?.[1];
    return value ? Number(value) : 0;
  };
  const width = attr("width");
  const height = attr("height");
  return width > 0 && height > 0 ? { width, height } : null;
}
