import { IS_WINDOWS } from "@/core/platform";
import {
  quotePathArg,
  quoteShellArg,
  type ShellDialect,
} from "@/core/shellQuote";

export async function pasteClipboardImage(
  save: () => Promise<string | null>,
  dialect: () => ShellDialect | null | Promise<ShellDialect | null>,
  reportError?: (error: unknown) => void,
): Promise<string | null> {
  let path: string | null;
  try {
    path = await save();
  } catch (error) {
    reportError?.(error);
    return null;
  }
  if (!path) return null;
  return imageArgument(path, await dialectOr(dialect));
}

export function imageArgument(path: string, dialect: ShellDialect) {
  if (!path || /[\u0000-\u001f\u007f]/.test(path)) return null;
  if (dialect !== "cmd")
    return `${quoteShellArg(path, dialect === "powershell")} `;
  const arg = quotePathArg(path, dialect);
  return arg === path ? `"${path}" ` : `${arg} `;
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
