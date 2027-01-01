import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { For, Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { messageDraft } from "./attachments/draft";
import type { Scope } from "./attachments/transfer";
import { draftContext, privateInput } from "./draft";
import { drafts, taskDraft } from "./draftStorage";
import { questionsLeft, rowKey } from "./questionRows";
import { readPart } from "./rowAnswer";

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
    const parts = new Set<string>();
    const revisions = store.earlier(
      scope,
      task.id,
      task.createdAt,
      active ? task.decision?.revision : undefined,
      parts,
    );
    if (active)
      for (const row of questionsLeft(task)) parts.delete(rowKey(row));
    let group = 0;
    return [...revisions, ...parts].map((revision) => {
      const about = taskDraft(`answer/${task.id}/${revision}`, task.createdAt);
      const saved = store.slot(scope, about);
      const discard = () => {
        if (!saved.current()) return;
        saved.remove();
        if (typeof revision === "number")
          messageDraft(scope, remote, about).clear();
      };
      const data = typeof revision === "string" && readPart(saved.initial);
      const text = data
        ? [...data.selected, data.text].filter(Boolean).join(", ")
        : saved.initial;
      let label = String(revision);
      if (typeof revision === "string") {
        const decision = task.decision;
        const matches = decision?.questions?.filter(
          (q) => q.revision === decision.revision && rowKey(q) === revision,
        );
        const question =
          matches?.length === 1 ? matches[0].question : undefined;
        label = `${revision.split("/")[0]} · ${question || `Group draft ${++group}`}`;
      }
      return {
        revision,
        text,
        discard,
        label: `Earlier answer draft · Task #${task.id} · Revision ${label}`,
      };
    });
  }
  return (
    <For each={earlier()} keyed={(d) => d.revision}>
      {(draft) => (
        <Show when={!privateInput.test(draft().text)}>
          <div class="flex flex-wrap items-center gap-1 text-xs text-koma-dim">
            <span class="wrap-anywhere">{draft().label}</span>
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
