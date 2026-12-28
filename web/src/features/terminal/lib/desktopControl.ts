import { controlledInput } from "@/core/terminalControl";
import { createSignal } from "solid-js";

type Grid = readonly [number, number];
const [viewers, setViewers] = createSignal<ReadonlyMap<number, Grid>>(
  new Map(),
);
const [cells, setCells] = createSignal<ReadonlyMap<number, Grid>>(new Map());
const grids = new Map<number, () => Promise<unknown>>();
const mine = new Set<number>();

export { cells, viewers };

function without(map: ReadonlyMap<number, Grid>, id: number) {
  if (!map.has(id)) return map;
  const next = new Map(map);
  next.delete(id);
  return next;
}

export function desktopTaken(id: number, cols: number, rows: number) {
  mine.delete(id);
  if (grids.has(id)) setViewers((old) => new Map(old).set(id, [cols, rows]));
}

export function forgetGrid(id: number) {
  grids.delete(id);
  mine.delete(id);
  setViewers((old) => without(old, id));
  setCells((old) => without(old, id));
}

export function desktopFit(
  id: number,
  resize: () => Promise<unknown>,
  cell?: Grid,
) {
  if (cell)
    setCells((old) => {
      const prev = old.get(id);
      return prev?.[0] === cell[0] && prev[1] === cell[1]
        ? old
        : new Map(old).set(id, cell);
    });
  grids.set(id, resize);
  return resize();
}

export async function desktopInput(
  id: number,
  write: (takeover?: string) => Promise<unknown>,
) {
  await controlledInput(id, write);
  if (!mine.has(id)) {
    mine.add(id);
    setViewers((old) => without(old, id));
    await grids.get(id)?.();
  }
}
