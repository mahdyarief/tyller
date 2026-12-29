import { defaultStorage } from "@/core/defaultStorage";
import { errorMessage } from "@/core/errorMessage";
import { createSignal } from "solid-js";
import { without } from "./attachments/markers";

// Keep likely credentials out of storage even before host validation.
export const privateInput =
  /-----BEGIN|(?:^|[^\w-])(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|AIza)|\beyJ|:\/\/[^/\s]*:|\bbearer\s|\b(?:password|passwd|secret|token|cookie|(?:api[_-]?)?key|authorization)["']?\s*[:=]/i;

// A host restart changes the boot ID. Keep unsent text with the Space on
// this client only. A paired browser must never share a draft across tabs.
export function composerDraft(spaceId: string, epoch: number, remote: boolean, images = () => 0, about?: string) {
  const key = `tyller.coordinator.draft:${JSON.stringify(about ? [spaceId, epoch, about] : [spaceId, epoch])}`;
  let store: Storage | null = null;
  let initial = "";
  try {
    store = remote ? window.sessionStorage : defaultStorage();
    initial = store?.getItem(key) ?? "";
    if (privateInput.test(initial)) store?.removeItem(key);
  } catch {
    // Storage can be disabled by the browser.
  }
  const [draft, setDraft] = createSignal(initial);
  let privateDraft = false;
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
      if (!text) privateDraft = false;
      if (!privateDraft) save(privateInput.test(text) ? "" : images() ? without(text, images()) : text);
    },
    // Do not restore a potentially delivered request as a new unsent draft.
    submitted() {
      save("");
    },
    rejected(text: string) {
      privateDraft = true;
      setDraft(text);
    },
    accepted() {
      privateDraft = false;
      setDraft("");
    },
  };
}

export function rejectionReason(error: unknown) {
  const code =
    error && typeof error === "object" && "code" in error
      ? error.code === "forbidden" ? errorMessage(error) : error.code
      : errorMessage(error);
  switch (code) {
    case "turn_busy":
      return "Wait for the reply or stop it first.";
    case "images_unsupported":
      return "This model can't read images. Switch models or remove the images.";
    case "invalid_image":
    case "image_unavailable":
      return "Message not sent. Remove the unavailable image and add it again.";
    case "image_message_too_large":
      return "Images must total 6 MiB or less.";
    case "memory_secret":
      return "Message not sent. Remove the secret before sending.";
    case "memory_invalid":
      return "Message not sent. Remove unsupported control characters.";
    case "invalid_request":
      return "Message not sent. Check the message and try again.";
    case "model_unavailable":
      return "Message not sent. Choose another model or the CLI default."
    case "stale_context":
      return "Message not sent. Check the current Space, agent and model.";
    case "terminal_input_required":
      return "This device needs permission to type in terminals to use Full access.";
    case "not granted":
      return "Message not sent. You need permission to send messages.";
  }
}
