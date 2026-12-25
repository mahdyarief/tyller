import { IS_WINDOWS } from "@/core/platform";

const MAX_OSC52_CLIPBOARD_BYTES = 1024 * 1024;

export function parseOsc7(data: string): string | null {
  const m = data.match(/^file:\/\/[^/]*(\/.*)$/);
  if (!m) return null;
  let path = m[1];
  // cmd.exe's PROMPT cannot escape or convert `$P`: its paths arrive literal,
  // with backslashes, so a folder named `a%20b` must not be percent-decoded.
  if (/^\/(?:[A-Za-z]:\\|\\\\)/.test(path)) {
    return path.slice(1).replace(/\\/g, "/");
  }
  try {
    path = decodeURIComponent(path);
  } catch {}
  // /C:/Users/foo -> C:/Users/foo so it's a valid Windows path.
  if (/^\/[A-Za-z]:/.test(path)) {
    path = path.slice(1);
  } else if (IS_WINDOWS) {
    // git-bash (MSYS) reports cwd as /c/Users/foo; map it to C:/Users/foo.
    const drive = path.match(/^\/([A-Za-z])(\/.*)?$/);
    if (drive) path = `${drive[1].toUpperCase()}:${drive[2] ?? "/"}`;
  }
  return path;
}

export function parseOsc52Clipboard(data: string): string | null {
  const parts = data.split(";");
  if (parts.length < 2) return null;
  const selection = parts[0] || "c";
  if (!selection.includes("c")) return null;
  const encoded = parts.slice(1).join(";");
  if (!encoded || encoded === "?") return null;
  if (encoded.length > Math.ceil((MAX_OSC52_CLIPBOARD_BYTES * 4) / 3) + 4) {
    return null;
  }
  const compact = encoded.replace(/\s/g, "");
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(compact)) return null;

  try {
    const bytes = Uint8Array.from(atob(compact), (c) => c.charCodeAt(0));
    if (bytes.byteLength > MAX_OSC52_CLIPBOARD_BYTES) return null;
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

/**
 * Progress a program reports with OSC 9;4 (ConEmu, Windows Terminal), for
 * example winget, PowerShell 7.5 or systemd tools. `percent` is null when the
 * program reports no number (indeterminate, or error/pause without one).
 *
 * Parser only for now: `@tyller/ghostty-core` has no progress event, so no
 * router case can deliver this live yet (integration request: a core
 * progress event, then wire it through the session like OSC 52).
 */
export type TerminalProgress = {
  readonly state: "normal" | "error" | "indeterminate" | "paused";
  readonly percent: number | null;
};

const PROGRESS_STATES = [null, "normal", "error", "indeterminate", "paused"] as const;

/**
 * State 0 removes the progress, 1 to 4 are normal, error, indeterminate and
 * paused; percent 255 (or anything outside 0-100) means none was given.
 * Returns null for state 0 and for unknown states.
 */
export function decodeTerminalProgress(
  state: number,
  percent: number,
): TerminalProgress | null {
  const name = PROGRESS_STATES[state];
  if (!name) return null;
  const known = percent >= 0 && percent <= 100;
  // A normal progress without a number shows as indeterminate.
  if (name === "normal" && !known)
    return { state: "indeterminate", percent: null };
  return {
    state: name,
    percent: known && name !== "indeterminate" ? percent : null,
  };
}

/**
 * Parses the OSC 9;4 payload (`4;<state>;<percent>`, with or without the
 * leading `9;`). Null means "no progress to show" — either the program
 * removed it (state 0) or the payload was not a valid 9;4.
 */
export function parseOsc94(data: string): TerminalProgress | null {
  const parts = data.trim().split(";");
  const fields = parts[0] === "9" ? parts.slice(1) : parts;
  if (fields[0] !== "4" || fields.length < 2) return null;
  const state = Number(fields[1]);
  const percent = fields[2] === undefined ? 255 : Number(fields[2]);
  if (!Number.isInteger(state) || !Number.isFinite(percent)) return null;
  return decodeTerminalProgress(state, percent);
}

const PROGRESS_RANK: Record<TerminalProgress["state"], number> = {
  error: 3,
  paused: 2,
  normal: 1,
  indeterminate: 0,
};

/**
 * The progress a tab shows for its panes: an error first, then a paused one,
 * then the one with the least done, so the bar never runs ahead of the work.
 */
export function selectTabProgress(
  byLeaf: ReadonlyMap<number, TerminalProgress>,
  leafIds: readonly number[],
): TerminalProgress | null {
  let best: TerminalProgress | null = null;
  for (const id of leafIds) {
    const p = byLeaf.get(id);
    if (!p) continue;
    if (
      !best ||
      PROGRESS_RANK[p.state] > PROGRESS_RANK[best.state] ||
      (PROGRESS_RANK[p.state] === PROGRESS_RANK[best.state] &&
        (p.percent ?? 101) < (best.percent ?? 101))
    )
      best = p;
  }
  return best;
}
