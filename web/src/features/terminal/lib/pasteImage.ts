import { IS_WINDOWS } from "@/core/platform";
import { quoteShellArg, type ShellDialect } from "@/core/shellQuote";
import { formatDroppedPaths } from "./quoteShellPath";

/**
 * Pastes the clipboard's image into a terminal by path: the backend saves it
 * as a PNG in `tyller-image` (this machine's temp folder, WSL through
 * `/mnt/<drive>`, or `~/.cache/tyller-image` on the server), and the quoted
 * path is what gets pasted, as a dropped file is. Null when the clipboard
 * holds no image.
 *
 * The save port is injected: the generated bindings have no paste-image
 * command yet (integration adds `pty_paste_image`), so there is deliberately
 * no default invoke here — an unwired port must not fail silently at
 * runtime. A save error is reported through `reportError` and yields null,
 * which makes the caller forward the paste key unchanged.
 */
export async function pasteClipboardImage(
  save: () => Promise<string | null>,
  dialect: () =>
    | ShellDialect
    | null
    | Promise<ShellDialect | null>,
  reportError?: (error: unknown) => void,
): Promise<string | null> {
  let path: string | null;
  try {
    path = await save();
  } catch (error) {
    reportError?.(error);
    return null;
  }
  // A path with control characters (including a newline) must never reach
  // the PTY: it would run as if typed.
  if (!path || /[\u0000-\u001f\u007f]/.test(path)) return null;
  const shellDialect = await dialectOr(dialect);
  // The saved image path always lives in a temp folder. Quote it for POSIX
  // even when it is clean, so a shell cannot split or change it. File drops
  // keep the clean-path pass-through in `quoteShellArg`.
  if (shellDialect === "posix") return `${quoteShellArg(path, false)} `;
  return formatDroppedPaths([path], shellDialect);
}

async function dialectOr(
  dialect: () => ShellDialect | null | Promise<ShellDialect | null>,
): Promise<ShellDialect> {
  try {
    const known = await dialect();
    if (known) return known;
  } catch {
    // A shell without a quoting dialect still gets a usable path.
  }
  return IS_WINDOWS ? "powershell" : "posix";
}
