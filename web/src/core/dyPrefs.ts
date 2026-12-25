// Preferences the dy build adds on top of the Rust settings model. They are
// UI-only, so they live in this origin's localStorage, which the main and
// Settings windows share; the `storage` event carries a change from one
// window to the other. Adding them to the Rust `Settings` struct would
// change the generated bindings.
import { createRoot, createSignal } from "solid-js";

export type DyPrefs = {
  /** Settings > General: the repository's branch in the status bar. */
  statusBarGitBranch: boolean;
  /** Settings > General: host CPU, memory and disk in the status bar. */
  statusBarResourceUsage: boolean;
  /** Settings > General: the port Live Server tries first. */
  liveServerBasePort: number;
};

export const DY_PREFS_KEY = "tyller.dy.prefs";
export const DEFAULT_DY_PREFS: DyPrefs = {
  statusBarGitBranch: true,
  statusBarResourceUsage: true,
  liveServerBasePort: 5500,
};

/** Reads stored preferences, keeping only well-formed values. */
export function parseDyPrefs(raw: string | null): DyPrefs {
  let value: unknown;
  try {
    value = raw ? JSON.parse(raw) : null;
  } catch {
    value = null;
  }
  const v = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  const port = v.liveServerBasePort;
  return {
    statusBarGitBranch:
      typeof v.statusBarGitBranch === "boolean" ? v.statusBarGitBranch : DEFAULT_DY_PREFS.statusBarGitBranch,
    statusBarResourceUsage:
      typeof v.statusBarResourceUsage === "boolean"
        ? v.statusBarResourceUsage
        : DEFAULT_DY_PREFS.statusBarResourceUsage,
    liveServerBasePort:
      typeof port === "number" && Number.isInteger(port) && port >= 1024 && port <= 65535
        ? port
        : DEFAULT_DY_PREFS.liveServerBasePort,
  };
}

function read(): DyPrefs {
  try {
    return parseDyPrefs(localStorage.getItem(DY_PREFS_KEY));
  } catch {
    return DEFAULT_DY_PREFS;
  }
}

const [prefs, setPrefs] = createRoot(() => createSignal<DyPrefs>(read()));
if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key === DY_PREFS_KEY) setPrefs(parseDyPrefs(event.newValue));
  });
}

export const dyPrefs = prefs;

export function setDyPref<K extends keyof DyPrefs>(key: K, value: DyPrefs[K]): void {
  const next = { ...prefs(), [key]: value };
  setPrefs(next);
  try {
    localStorage.setItem(DY_PREFS_KEY, JSON.stringify(next));
  } catch {
    // Without storage the change lasts until the window closes.
  }
}
