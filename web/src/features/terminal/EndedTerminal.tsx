import { Button } from "@/ui/button";
import { Show } from "solid-js";

/** Why a worker's tab has no terminal any more, as the host tells it. */
export type WorkerEnd = {
  tabId: number;
  pane: number;
  runId: string;
  by: "coordinator" | "person" | "followup" | "itself";
  reported: boolean;
  at: number;
};

export function endedText(end: WorkerEnd | undefined): string {
  if (!end) return "This terminal ended";
  const at = new Date(end.at).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  if (end.by === "coordinator")
    return `Worker stopped by the coordinator at ${at}`;
  if (end.by === "person") return `Worker stopped by you at ${at}`;
  if (end.by === "followup") return `Worker stopped at ${at} for its next task`;
  return end.reported
    ? `Worker ended at ${at}, after its report`
    : `Worker ended without a report at ${at}`;
}

/** The line under the last screen of a terminal that is gone. */
export function EndedTerminal(props: {
  end?: WorkerEnd;
  onOpenTask?: (runId: string) => void;
  onClose?: () => void;
}) {
  return (
    <div
      data-ended-terminal
      class="flex w-full shrink-0 flex-wrap items-center gap-2 border-t border-border bg-card px-3 py-2 text-xs text-foreground"
    >
      <span role="status" class="min-w-0 flex-1 basis-48 break-words">
        {endedText(props.end)}
      </span>
      <div class="flex shrink-0 gap-2">
        <Show when={props.onOpenTask && props.end}>
          {(end) => (
            <Button
              size="sm"
              variant="outline"
              onClick={() => props.onOpenTask?.(end().runId)}
            >
              Open task
            </Button>
          )}
        </Show>
        <Show when={props.onClose}>
          <Button size="sm" variant="outline" onClick={() => props.onClose?.()}>
            Close tab
          </Button>
        </Show>
      </div>
    </div>
  );
}
