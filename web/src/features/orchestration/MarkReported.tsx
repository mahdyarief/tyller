import { Button } from "@/ui/button";
import { Show } from "solid-js";
import { agentName } from "./AgentSelect";
import type { Run } from "./WorkerPanel";

/** A worker the person gave its prompt may never report, so the person can. */
export function MarkReported(props: { run?: Run; disabled?: boolean; mark: (run: Run) => void }) {
  return (
    <Show when={props.run?.canReport && props.run.status !== "waiting_paste" ? props.run : undefined}>
      {(run) => (
        <>
          <span class="w-full break-words text-koma-dim">
            {run().provider ? agentName(run().provider!) : "This agent"} may not report by itself. When it is finished, start the review here.
          </span>
          <Button size="sm" class="max-sm:min-h-11 pointer-coarse:min-h-11" disabled={props.disabled} onClick={() => props.mark(run())}>
            Mark as reported
          </Button>
        </>
      )}
    </Show>
  );
}
