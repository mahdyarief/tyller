import { AdaptedGhosttyTerminalModel } from "@/features/terminal/ghostty/AdaptedGhosttyTerminalModel";
import type { Rgb as PackedRgb } from "@/features/terminal/ghostty/core/packedCells";
import { resolveCursorText } from "@/features/terminal/ghostty/gpu/cursorText";
import {
  readTerminalGpuTheme,
  type TerminalFontSpec,
  type TerminalGpuTheme,
} from "@/features/terminal/ghostty/gpu/terminalVisuals";
import { TyllerGhostty } from "@tyller/ghostty-core/adapted";
import type { GhosttyTerminalEvent } from "@tyller/ghostty-core/protocol";
import type { RemoteTheme } from "./feed";

/** The core is compiled once and shared; every terminal gets its own memory. */
let core: Promise<TyllerGhostty> | null = null;

export function loadGhosttyCore(): Promise<TyllerGhostty> {
  core ??= TyllerGhostty.load();
  return core;
}

/** The stack the desktop's default theme resolves to, for the web page. */
export const WEB_TERMINAL_FONT: TerminalFontSpec = {
  family:
    '"JetBrains Mono NL", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
  size: 13,
  lineHeight: 1.3,
  letterSpacing: 0,
  weight: "400",
};

export function createRemoteModel(
  ghostty: TyllerGhostty,
  cols: number,
  rows: number,
  onEvent?: (event: GhosttyTerminalEvent) => void,
  scrollback?: number,
): AdaptedGhosttyTerminalModel {
  return new AdaptedGhosttyTerminalModel(ghostty, {
    backend: "ghostty-webgl",
    cols,
    rows,
    onEvent,
    config: { scrollbackLimit: scrollback },
  });
}

/** The desktop's colours when the session has none to send. */
export function fallbackTheme(): TerminalGpuTheme {
  try {
    return readTerminalGpuTheme();
  } catch {
    return {
      background: [20, 20, 20],
      foreground: [220, 220, 220],
      cursor: [220, 220, 220],
      cursorText: [20, 20, 20],
      selection: { color: [80, 120, 200], alpha: 0.3 },
      palette: [
        [0, 0, 0],
        [205, 49, 49],
        [13, 188, 121],
        [229, 229, 16],
        [36, 114, 200],
        [188, 63, 188],
        [17, 168, 205],
        [229, 229, 229],
        [102, 102, 102],
        [241, 76, 76],
        [35, 209, 139],
        [245, 245, 67],
        [59, 142, 234],
        [214, 112, 214],
        [41, 184, 219],
        [229, 229, 229],
      ],
    };
  }
}

function rgb(color: readonly [number, number, number]): PackedRgb {
  return [color[0]!, color[1]!, color[2]!];
}

/** The PTY's own theme, which is what the terminal on the desktop shows. */
export function gpuThemeFromRemote(
  theme: RemoteTheme,
  fallback: TerminalGpuTheme,
): TerminalGpuTheme {
  if (theme.palette.length < 16) return fallback;
  const background = rgb(theme.background);
  const cursor = rgb(theme.cursor);
  return {
    background,
    foreground: rgb(theme.foreground),
    cursor,
    cursorText: resolveCursorText(cursor, null, background),
    selection: { color: rgb(theme.palette[4] ?? [80, 120, 200]), alpha: 0.3 },
    palette: theme.palette.slice(0, 16).map(rgb),
  };
}
