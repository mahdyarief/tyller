/**
 * Each `/app` tab keeps the tab id the server minted for it in
 * `sessionStorage`, so a reload finds its relay label (and its spaces) again.
 * A duplicated tab copies `sessionStorage` too: before reusing a stored id, a
 * page asks the other open pages whether one of them holds it. A reload asks
 * after its old document is gone, so nobody answers. BroadcastChannel also
 * works over plain HTTP, unlike `navigator.locks`.
 */

export const TAB_STORAGE_KEY = "tyller.solid2.app.tab";
export const TAB_CHANNEL = "tyller-solid2-app-tabs";
export const CLAIM_WAIT_MS = 150;

export interface TabChannel {
  postMessage(message: unknown): void;
  onmessage: ((event: MessageEvent) => void) | null;
}

/** The stored id, or null when another open page answers that it holds it. */
export function checkStoredTab(
  stored: string | null,
  channel: TabChannel | null,
  waitMs = CLAIM_WAIT_MS,
): Promise<string | null> {
  if (!stored || !channel) return Promise.resolve(stored);
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      channel.onmessage = null;
      resolve(stored);
    }, waitMs);
    channel.onmessage = (event) => {
      if ((event.data as { taken?: unknown } | null)?.taken !== stored) return;
      clearTimeout(timer);
      channel.onmessage = null;
      resolve(null);
    };
    channel.postMessage({ claim: stored });
  });
}

/** From now on, tell a page that asks for `tab` that this page holds it. */
export function answerClaims(channel: TabChannel | null, tab: string): void {
  if (!channel) return;
  channel.onmessage = (event) => {
    if ((event.data as { claim?: unknown } | null)?.claim === tab) {
      channel.postMessage({ taken: tab });
    }
  };
}
