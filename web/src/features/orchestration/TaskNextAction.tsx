import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { createTaskItemRow } from "./taskItemRowState";

export function TaskNextAction(props: {
  row: ReturnType<typeof createTaskItemRow>;
  opened?: boolean;
}) {
  return (
    <Show
      when={
        props.row.quiet() && props.row.newest()?.tabId != null && !props.opened
      }
      fallback={
        <Show when={props.row.nextAction()}>
          {(action) => (
            <div class="col-span-full flex min-w-0 flex-wrap items-center gap-2">
              <Show
                when={
                  (props.opened || action().text !== "Waiting for worker") &&
                  action().text
                }
              >
                {(text) => <span>{text()}</span>}
              </Show>
              <Show when={action().review}>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={props.row.reviewResult}
                >
                  Review result
                </Button>
              </Show>
              <Show when={!props.opened && action().tab != null}>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={props.row.focusDecision}
                >
                  Open tab
                </Button>
              </Show>
            </div>
          )}
        </Show>
      }
    >
      <Button
        class="col-span-full justify-self-start"
        size="sm"
        variant="secondary"
        onClick={() => {
          const tab = props.row.newest()?.tabId;
          if (tab != null) props.row.session.focus(tab);
        }}
      >
        Open terminal
      </Button>
    </Show>
  );
}
