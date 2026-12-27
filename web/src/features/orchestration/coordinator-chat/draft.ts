import { createSignal } from "solid-js";
import { defaultStorage } from "@/core/defaultStorage";

// A host restart changes the boot ID. Keep unsent text with the Space on
// this client only. A paired browser must never share a draft across tabs.
export function composerDraft(spaceId: string, epoch: number, remote: boolean) {
  const key = `tyller.coordinator.draft:${JSON.stringify([spaceId, epoch])}`;
  let store: Storage | null = null;
  let initial = "";
  try {
    store = remote ? window.sessionStorage : defaultStorage();
    initial = store?.getItem(key) ?? "";
  } catch {
    // Storage can be disabled by the browser.
  }
  const [draft, setDraft] = createSignal(initial);
  function save(text: string) {
    try {
      if (text && new TextEncoder().encode(text).length <= 32768)
        store?.setItem(key, text);
      else store?.removeItem(key);
    } catch {
      // Keep the in-memory editor usable even when storage is full.
    }
  }
  return {
    draft,
    edit(text: string) {
      setDraft(text);
      save(text);
    },
    // Do not restore a potentially delivered request as a new unsent draft.
    submitted() {
      save("");
    },
    accepted() {
      setDraft("");
    },
  };
}
