// Input is already serialized by sendInput / BoundedPtyWriter. Keep its write
// slot until the person decides, so following keys cannot pass the first one.
export class InputDeclined extends Error {}

// Only known viewers need a preflight. The host still checks every write.
export const remoteViewers = new Set<number>();

export async function controlledInput(
  id: number,
  write: (takeover?: string) => Promise<unknown>,
): Promise<void> {
  let takeover: string | undefined;
  for (;;) {
    try {
      await write(takeover);
      return;
    } catch (error) {
      const challenge = /^control-required:(\d+)$/.exec(
        error instanceof Error ? error.message : String(error),
      );
      if (!challenge) throw error;
      const pane = document.querySelector<HTMLElement>(
        `[data-control-pty="${id}"]`,
      );
      const { ask } = await import("./terminalControlPrompt");
      if (!(await ask(id, pane))) throw new InputDeclined();
      takeover = challenge[1];
    }
  }
}
