import { Button } from "@/ui/button";
import { Show } from "solid-js";
import { agentName } from "./AgentSelect";
import type { WorkerSession } from "./WorkerPanel";

export function ConfirmStop(props: {
  session: WorkerSession;
  target: ReturnType<WorkerSession["confirmStop"]>;
  small?: boolean;
}) {
  const session = props.session;
  return (
    <Show when={props.target}>
      {(stop) => (
        <div
          role="group"
          aria-label={`Confirm stop ${stop().tabName}`}
          class={`flex flex-col gap-1 border-l-2 border-destructive pl-2 text-xs ${props.small ? "" : "ml-9"}`}
        >
          <p class="break-words">
            Stop {stop().tabName} ·{" "}
            {stop().provider
              ? agentName(stop().provider ?? "")
              : "unknown agent"}
            ? Stops the worker process and may lose unsaved work.
          </p>
          <div class="flex flex-wrap gap-2">
            <Button
              size={props.small ? "sm" : undefined}
              variant="destructive"
              disabled={session.busy()}
              onClick={() => session.confirmStopRun()}
            >
              Confirm stop
            </Button>
            <Button
              size={props.small ? "sm" : undefined}
              variant="outline"
              disabled={session.busy()}
              onClick={() => session.setConfirmStop(undefined)}
            >
              Cancel
            </Button>
          </div>
        </div>
      )}
    </Show>
  );
}
