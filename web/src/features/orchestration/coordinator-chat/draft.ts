import { errorMessage } from "@/core/errorMessage";
import {
  remoteContextKey,
  subscribeRemoteContext,
} from "@/core/remoteWorkspace";
import { createSignal, onCleanup } from "solid-js";
import { newRequestId } from "../approveGroup";
import { without } from "./attachments/markers";
import type { Scope } from "./attachments/transfer";
import type { Submission } from "./draftReceipt";
import { drafts } from "./draftStorage";

// Keep likely credentials out of storage even before host validation.
export const privateInput =
  /-----BEGIN|(?:^|[^\w-])(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|AIza)|\beyJ|:\/\/[^/\s]*:|\bbearer\s|\b(?:password|passwd|secret|token|cookie|(?:api[_-]?)?key|authorization)["']?\s*[:=]/i;

/** Remount editors when a tab changes ownership, even in the same document. */
export function draftContext(scope?: Scope) {
  const [context, change] = createSignal(remoteContextKey());
  onCleanup(subscribeRemoteContext(() => change(remoteContextKey())));
  return () =>
    JSON.stringify([context(), scope?.spaceId, scope?.activationEpoch]);
}

// A host restart changes the boot ID. Keep unsent text with the Space on
// this client only. A paired browser must never share a draft across tabs.
export function composerDraft(
  spaceId: string,
  epoch: number,
  remote: boolean,
  images = () => 0,
  about?: string,
) {
  const slot = drafts(remote).slot({ spaceId, activationEpoch: epoch }, about);
  const sensitive = privateInput.test(slot.initial);
  if (sensitive) slot.remove();
  const [draft, setDraft] = createSignal(sensitive ? "" : slot.initial);
  const recovery = sensitive ? undefined : slot.recovery;
  const comment = about?.startsWith("comment/");
  // This model can outlive a mounted editor when it holds uploaded images.
  const [origin, setOrigin] = createSignal<
    Pick<Submission, "generation" | "choiceRevision"> | "incomplete" | undefined
  >(comment && recovery?.incomplete ? "incomplete" : recovery?.retry);
  let privateDraft = false;
  return {
    draft,
    inContext: slot.inContext,
    canRetain: () => !privateDraft && !privateInput.test(draft()),
    version: slot.version,
    request: () => (slot.version().request ??= newRequestId()),
    forgetRequest: () => {
      slot.version().request = undefined;
    },
    edit(text: string) {
      setOrigin(undefined);
      setDraft(text);
      if (!text) privateDraft = false;
      if (privateDraft) return slot.save("");
      const plain = images() ? without(text, images()) : text;
      const safe =
        !text.includes("\0") &&
        !privateInput.test(text) &&
        !privateInput.test(plain) &&
        new TextEncoder().encode(plain).length <= 32768;
      slot.save(safe ? plain : "");
    },
    recovery,
    origin,
    submitted(message: Submission) {
      if (comment) {
        const { generation, choiceRevision } = message;
        setOrigin({ generation, choiceRevision });
      }
      slot.submitted(message);
    },
    refused() {
      setOrigin(undefined);
      slot.refused();
    },
    rejected(text: string) {
      slot.remove();
      privateDraft = true;
      setDraft(text);
    },
    accepted(version = slot.version()) {
      if (version !== slot.version()) return false;
      slot.remove();
      setOrigin(undefined);
      privateDraft = false;
      setDraft("");
      return true;
    },
  };
}

export function rejectionCode(error: unknown) {
  const code =
    error && typeof error === "object" && "code" in error
      ? error.code === "forbidden"
        ? errorMessage(error)
        : error.code
      : errorMessage(error);
  return code;
}

export function rejectionReason(error: unknown) {
  switch (rejectionCode(error)) {
    case "context_review_required":
      return "Message not sent. Review context for this session.";
    case "continue_required":
      return "Check the interrupted replies and choose Continue or End reply for each one before using /clear.";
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
      return "Message not sent. Choose another model or the CLI default.";
    case "stale_context":
      return "Message not sent. Check the current Space, agent and model.";
    case "terminal_input_required":
      return "This device needs permission to type in terminals to use Full access.";
    case "not granted":
      return "Message not sent. You need permission to send messages.";
  }
}
