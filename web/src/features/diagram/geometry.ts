export type Box = { kind?: string; x: number; y: number; w: number; h: number };
export type Point = { x: number; y: number };

export function snap(value: number, grid: number): number {
  return grid > 0 ? Math.round(value / grid) * grid : Math.round(value);
}

/** Where the ray from `from`'s centre to `to`'s centre leaves `from`'s box. */
function exit(from: Box, to: Box): Point {
  const cx = from.x + from.w / 2;
  const cy = from.y + from.h / 2;
  const dx = to.x + to.w / 2 - cx;
  const dy = to.y + to.h / 2 - cy;
  if (dx === 0 && dy === 0) return { x: cx, y: cy };
  const u = Math.abs((2 * dx) / from.w);
  const v = Math.abs((2 * dy) / from.h);
  const k =
    1 /
    (from.kind === "diamond"
      ? u + v
      : from.kind === "ellipse"
        ? Math.hypot(u, v)
        : Math.max(u, v));
  return { x: cx + dx * k, y: cy + dy * k };
}

export function edgeGeometry(
  edge: { from: string; to: string },
  boxes: Map<string, Box>,
) {
  const from = boxes.get(edge.from);
  const to = boxes.get(edge.to);
  if (!from || !to) return null;
  const start = exit(from, to);
  const end = exit(to, from);
  return {
    start,
    end,
    label: { x: (start.x + end.x) / 2, y: (start.y + end.y) / 2 },
  };
}

export type EdgeGeometry = NonNullable<ReturnType<typeof edgeGeometry>>;
