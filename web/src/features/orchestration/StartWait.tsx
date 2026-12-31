import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { Run, TaskItem } from "./workerSessionModel";

export function startReason(run?: Run, task?: TaskItem, currentId?: string) {
  if (
    task &&
    (task.status === "done" ||
      task.status === "canceled" ||
      (currentId ?? task.runs?.at(-1)) !== run?.runId)
  )
    return;
  if (!run?.canSend || run.byHand || run.status !== "waiting_paste") return;
  switch (run.wait?.reason) {
    case "trust":
      return "Possible trust prompt";
    case "sign_in":
      return "Possible sign-in prompt";
    case "input":
      return "Possible input prompt";
    case "timeout":
      return "Agent took too long to get ready";
    case "unknown":
      return "Couldn’t confirm readiness";
    default:
      return undefined;
  }
}

export default function StartWait(props: {
  run?: Run;
  task?: TaskItem;
  focus: (tabId: number) => void;
  showButton: boolean;
}) {
  return (
    <Show when={startReason(props.run, props.task)}>
      {(reason) => (
        <div class="flex min-w-0 flex-wrap items-center gap-2">
          <span role="status" class="break-words text-koma-dim">
            {reason()}
          </span>
          <Show when={props.showButton && props.run?.tabId !== undefined}>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                const tab = props.run?.tabId;
                if (tab !== undefined) props.focus(tab);
              }}
            >
              Open tab
            </Button>
          </Show>
        </div>
      )}
    </Show>
  );
}
