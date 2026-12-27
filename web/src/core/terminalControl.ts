// Input is already serialized by sendInput / BoundedPtyWriter. Keep its write
// slot until the person decides, so following keys cannot pass the first one.
export class InputDeclined extends Error {}

// Only known viewers need a preflight. The host still checks every write.
export const remoteViewers = new Set<number>();

const questions = new Map<number, Promise<boolean>>();

function ask(id: number): Promise<boolean> {
  const existing = questions.get(id);
  if (existing) return existing;
  const question = new Promise<boolean>((resolve) => {
    const pane = document.querySelector<HTMLElement>(
      `[data-control-pty="${id}"]`,
    );
    const panel = document.createElement("div");
    panel.setAttribute("role", "alertdialog");
    panel.setAttribute("aria-label", "In use on another device. Take control?");
    panel.className = `${pane ? "absolute" : "fixed"} inset-x-2 top-1/2 -translate-y-1/2 z-50 mx-auto max-w-sm rounded-md border bg-popover p-3 text-sm text-popover-foreground shadow-lg`;
    panel.textContent = "In use on another device. Take control?";
    const actions = document.createElement("div");
    actions.className = "mt-2 flex flex-wrap justify-end gap-2";
    const finish = (accepted: boolean) => {
      observer.disconnect();
      panel.remove();
      questions.delete(id);
      resolve(accepted);
    };
    const observer = new MutationObserver(() => {
      if (
        !panel.isConnected ||
        (pane && pane.dataset.controlPty !== String(id))
      )
        finish(false);
    });
    for (const take of [false, true]) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = take
        ? "min-h-10 rounded bg-primary px-3 text-primary-foreground"
        : "min-h-10 rounded border px-3";
      button.textContent = take ? "Take control" : "Discard input";
      button.onpointerdown = (event) => event.preventDefault();
      button.onclick = () => finish(take);
      actions.append(button);
    }
    panel.append(actions);
    (pane ?? document.body).append(panel);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["data-control-pty"],
    });
  });
  questions.set(id, question);
  return question;
}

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
      if (!(await ask(id))) throw new InputDeclined();
      takeover = challenge[1];
    }
  }
}
