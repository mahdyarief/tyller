import { controlledInput } from "@/core/terminalControl";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import { TERMINAL_RIGHT_GUTTER_CSS_PX } from "../ghostty/gpu/terminalFit";

type Grid = readonly [number, number];
const [viewers, setViewers] = createSignal<ReadonlyMap<number, Grid>>(
  new Map(),
);
const [cells, setCells] = createSignal<ReadonlyMap<number, Grid>>(new Map());
const grids = new Map<number, () => Promise<unknown>>();
const mine = new Set<number>();
export const desktopViewer = (id?: number) =>
  id !== undefined && viewers().has(id);

// Keep the native surface at the host grid even when this pane is narrower.
// The surrounding pane scrolls instead of shrinking the shared shell.
export function viewerBounds(id?: number) {
  if (id === undefined) return;
  const grid = viewers().get(id);
  const cell = cells().get(id);
  if (!grid || !cell) return;
  const scale = window.devicePixelRatio || 1;
  return {
    width: `${(grid[0] * cell[0]) / scale + TERMINAL_RIGHT_GUTTER_CSS_PX}px`,
    height: `${(grid[1] * cell[1]) / scale}px`,
  };
}

function without(map: ReadonlyMap<number, Grid>, id: number) {
  if (!map.has(id)) return map;
  const next = new Map(map);
  next.delete(id);
  return next;
}

export function watchDesktopControl() {
  if (!isTauri()) return;
  const stop = listen<[number, number, number]>(
    "tyller:pty-taken",
    ({ payload: [id, cols, rows] }) => {
      mine.delete(id);
      if (grids.has(id))
        setViewers((old) => new Map(old).set(id, [cols, rows]));
    },
  );
  return () => void stop.then((dispose) => dispose());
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
