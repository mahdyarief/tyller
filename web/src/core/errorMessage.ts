/** The tab an action named is closed already, so nothing is left to do. */
export const TAB_GONE = {
  code: "tab_gone",
  message: "That tab is already closed.",
} as const;

/** The browser's host answers with a code, the desktop with `UnknownTab`. */
export function isTabGone(error: unknown): boolean {
  return (
    error === "UnknownTab" ||
    (error as { code?: unknown } | null)?.code === TAB_GONE.code
  );
}

/** IPC rejections can be plain `{ code, message }` objects, not Error instances. */
export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object") {
    const message = (error as { message?: unknown }).message;
    if (typeof message === "string") return message;
  }
  return String(error);
}
