import type { Stamp } from "@/core/bindings";
import { TAB_GONE } from "@/core/errorMessage";

const MAX_RETRIES = 3;
const WAIT_MS = 3000;

/** The host refused an action because the workspace moved on; nothing ran. */
function isStaleRevision(error: unknown): boolean {
  if (typeof error === "string") return error.startsWith("RevisionConflict");
  return (error as { code?: unknown } | null)?.code === "stale_revision";
}

async function newerStamp(read: () => Stamp, stale: Stamp) {
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const current = read();
    if (current.rev !== stale.rev || current.bootId !== stale.bootId)
      return current;
    if (Date.now() >= deadline) return null;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

let last: Promise<unknown> = Promise.resolve();

/**
 * Sends a workspace action under the revision the page shows, again once a
 * newer one arrives if the host refused it as stale. One at a time, so an
 * action sent again never lands after a newer one. Tab ids start again with the
 * host, so an action on a tab (`onTab`) is never sent to another one.
 */
export function sendStamped<T>(
  read: () => Stamp,
  send: (base: Stamp) => Promise<T>,
  onTab: boolean,
): Promise<T> {
  const { bootId } = read();
  const sent = last.then(async () => {
    // Copied: the rendered stamp is a live store that changes in place.
    let base = { ...read() };
    for (let attempt = 0; ; attempt += 1) {
      if (onTab && base.bootId !== bootId) throw TAB_GONE;
      try {
        return await send(base);
      } catch (error) {
        if (attempt >= MAX_RETRIES || !isStaleRevision(error)) throw error;
        const fresh = await newerStamp(read, base);
        if (!fresh) throw error;
        base = { ...fresh };
      }
    }
  });
  last = sent.catch(() => {});
  return sent;
}
