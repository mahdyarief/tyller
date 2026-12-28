import { createSignal } from "solid-js";
import { composerDraft } from "./draft";

const histories = new Map<string, string[]>();
const privateText =
  /-----BEGIN|(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|AIza)|\beyJ|:\/\/[^/\s]*:|\bbearer\s|\b(?:password|passwd|secret|token|cookie|(?:api[_-]?)?key|authorization)["']?\s*[:=]/i;

export function recalledDraft(space: string, epoch: number, remote: boolean) {
  const saved = composerDraft(space, epoch, remote);
  const key = JSON.stringify([space, epoch, remote]);
  const [preview, show] = createSignal<string>();
  let index = -1;
  function reset() {
    index = -1;
    show(undefined);
  }
  return {
    ...saved,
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
        message.images?.length ||
        privateText.test(message.text)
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
        !history?.length ||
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
