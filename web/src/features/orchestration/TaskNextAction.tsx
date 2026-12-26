import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { createTaskItemRow } from "./taskItemRowState";

export function TaskNextAction(props: {
  row: ReturnType<typeof createTaskItemRow>;
  opened?: boolean;
}) {
  return (
    <Show when={props.row.nextAction()}>
      {(action) => (
        <div class="col-start-2 col-end-4 flex min-w-0 flex-wrap items-center gap-2">
          <Show when={action().text}>{(text) => <span>{text()}</span>}</Show>
          <Show when={action().review}>
            <Button size="sm" variant="outline" onClick={props.row.reviewResult}>
              Review result
            </Button>
          </Show>
          <Show when={!props.opened && action().tab != null}>
            <Button size="sm" variant="outline" onClick={props.row.focusDecision}>
              Open tab
            </Button>
          </Show>
        </div>
      )}
    </Show>
  );
}
