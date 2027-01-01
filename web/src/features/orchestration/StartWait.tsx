import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { Run, TaskItem } from "./workerSessionModel";

const REASONS: Partial<Record<string, string>> = {
  trust: "Possible trust prompt",
  sign_in: "Possible sign-in prompt",
  input: "Possible input prompt",
  timeout: "Agent took too long to get ready",
  unknown: "Couldn’t confirm readiness",
};

/** Why this run waits for its brief. The caller passes the current run of the task. */
export function startReason(run?: Run, task?: TaskItem) {
  if (task?.status === "done" || task?.status === "canceled") return;
  if (!run?.canSend || run.byHand || run.status !== "waiting_paste") return;
  return run.wait?.reason && REASONS[run.wait.reason];
}

export default function StartWait(props: {
  run?: Run;
  focus: (tabId: number) => void;
  showButton: boolean;
}) {
  return (
    <Show when={startReason(props.run)}>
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
