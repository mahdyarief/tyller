import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TERMINAL_RIGHT_GUTTER_CSS_PX } from "../ghostty/gpu/terminalFit";
import { cells, desktopTaken, viewers } from "./desktopControl";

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

export function watchDesktopControl() {
  if (!isTauri()) return;
  const stop = listen<[number, number, number]>(
    "tyller:pty-taken",
    ({ payload: [id, cols, rows] }) => {
      desktopTaken(id, cols, rows);
    },
  );
  return () => void stop.then((dispose) => dispose());
}
