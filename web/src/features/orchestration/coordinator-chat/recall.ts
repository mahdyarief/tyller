import { remoteContextKey } from "@/core/remoteWorkspace";
import { createSignal } from "solid-js";
import { messageDraft } from "./attachments/draft";
import type { Scope } from "./attachments/transfer";
import { privateInput } from "./draft";

const histories = new Map<string, string[]>();
export function recalledDraft(scope: Scope, remote: boolean) {
  const saved = messageDraft(scope, remote);
  const key = JSON.stringify([
    scope.spaceId,
    scope.activationEpoch,
    remote,
    remote ? remoteContextKey() : "",
  ]);
  const [preview, show] = createSignal<string>();
  let index = -1;
  function reset() {
    index = -1;
    show(undefined);
  }
  return {
    media: saved,
    submitted: saved.submitted,
    draft: () => preview() ?? saved.draft(),
    edit(text: string) {
      reset();
      saved.edit(text);
    },
    rejected(text: string) {
      reset();
      saved.rejected(text);
    },
    accepted(message: { text: string; images?: string[] }) {
      reset();
      saved.accepted();
      if (
        !message.text.trim() ||
        (message.images?.length && !message.text.includes("[Image #")) ||
        privateInput.test(message.text)
      )
        return;
      const history = histories.get(key) ?? [];
      history.unshift(message.text);
      history.length = Math.min(history.length, 50);
      histories.set(key, history);
    },
    recall(direction: "ArrowUp" | "ArrowDown" | "Escape") {
      const history = histories.get(key);
      if (
        !history?.length || saved.items().length ||
        (index < 0 && (direction !== "ArrowUp" || saved.draft()))
      )
        return false;
      if (direction === "Escape" || (direction === "ArrowDown" && index === 0))
        reset();
      else {
        index = Math.min(
          index + (direction === "ArrowUp" ? 1 : -1),
          history.length - 1,
        );
        show(history[index]);
      }
      return true;
    },
  };
}
