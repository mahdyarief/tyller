import { commands, type ShellInfo } from "@/core/commands";

export type { ShellInfo };

let cached: Promise<ShellInfo[]> | null = null;

/** The installed shells, asked once per window (a failure asks again). */
export function listShells(): Promise<ShellInfo[]> {
  if (!cached) {
    cached = commands.ptyListShells().catch((error: unknown) => {
      cached = null;
      throw error;
    });
  }
  return cached;
}

/** For tests: forget what was listed. */
export function resetShellsForTest(): void {
  cached = null;
}

/**
 * The shell a new tab gets without a choice: the setting's, or, on Auto,
 * the first listed (the list is in the order Auto tries them on Windows).
 */
export function defaultShellPath(
  shells: readonly ShellInfo[],
  setting: string,
): string | null {
  if (setting && shells.some((s) => s.path === setting)) return setting;
  return shells[0]?.path ?? null;
}

/** Invalidate on every reconnect. Older servers only offer their login shell. */
export function remoteShellLoader(fetch: (host: string) => Promise<string[]>) {
  let current:
    | { host: string; epoch: number; result: Promise<ShellInfo[]> }
    | undefined;
  return (host: string, epoch: number) => {
    if (current?.host === host && current.epoch === epoch)
      return current.result;
    const result: Promise<ShellInfo[]> = fetch(host)
      .then((paths) =>
        current?.result !== result
          ? []
          : paths
              .filter((path) =>
                /^\/(?:usr\/(?:local\/)?)?bin\/[a-z0-9-]+$/i.test(path),
              )
              .map((path) => ({
                name: path.split("/").pop()!,
                path,
                integrated: false,
              })),
      )
      .catch(() => []);
    current = { host, epoch, result };
    return result;
  };
}
