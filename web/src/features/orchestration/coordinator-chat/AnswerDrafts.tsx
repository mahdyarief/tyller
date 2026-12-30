import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { For, Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { messageDraft } from "./attachments/draft";
import type { Scope } from "./attachments/transfer";
import { draftContext, privateInput } from "./draft";
import { drafts, taskDraft } from "./draftStorage";

// An answer from a different device may remove the editor altogether.
// Only offer the local text on its own task, never insert it in another ask.
export function AnswerDrafts(props: { scope?: Scope; task: TaskItem }) {
  const context = draftContext();
  function earlier() {
    context();
    const remote = isRemoteWorkspace();
    const { scope, task } = props;
    if (!scope) return [];
    const active = task.status === "needs_you" && !task.decision?.answer;
    const store = drafts(remote);
    return store
      .earlier(
        scope,
        task.id,
        task.createdAt,
        active ? task.decision?.revision : undefined,
      )
      .map((revision) => {
        const about = taskDraft(
          `answer/${task.id}/${revision}`,
          task.createdAt,
        );
        const saved = store.slot(scope, about);
        const discard = () => {
          if (!saved.current()) return;
          const media = messageDraft(scope, remote, about);
          saved.remove();
          media.clear();
        };
        return { revision, text: saved.initial, discard };
      });
  }
  return (
    <For each={earlier()} keyed={(d) => d.revision}>
      {(draft) => (
        <Show when={!privateInput.test(draft().text)}>
          <div class="flex flex-wrap items-center gap-1 text-xs text-koma-dim">
            <span>
              Earlier answer draft · #{props.task.id} · question{" "}
              {draft().revision}
            </span>
            <CopyButton label="Copy draft" text={draft().text} />
            <Button
              variant="ghost"
              size="sm"
              class="max-sm:min-h-11"
              onClick={() => draft().discard()}
            >
              Discard draft
            </Button>
          </div>
        </Show>
      )}
    </For>
  );
}
