import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { createTaskItemRow } from "./taskItemRowState";
import type { TaskReview } from "./taskReviews";

export function TaskNextAction(props: {
  row: ReturnType<typeof createTaskItemRow>;
  /** Its own action or an automatic review comes first. */
  review?: TaskReview;
  opened?: boolean;
}) {
  const step = () => props.review ? undefined : props.row.nextStep();
  return (
    <Show
      when={
        props.row.quiet() && props.row.newest()?.tabId != null && !props.opened
      }
      fallback={
        <Show when={props.row.nextAction()}>
          {(action) => (
            <div class="contents">
              <Show when={step()}>
                {(next) => (
                  <Button size="sm" class="max-sm:min-h-11 pointer-coarse:min-h-11" disabled={props.row.session.busy()} onClick={() => next().run()}>
                    {next().label}
                  </Button>
                )}
              </Show>
              <Show
                when={
                  !step() && !props.review?.note &&
                  (props.opened || action().text !== "Waiting for worker") &&
                  action().text
                }
              >
                {(text) => <span class="text-koma-dim">{text()}</span>}
              </Show>
              <Show when={action().review && !props.opened}>
                <Button
                  size="sm"
                  variant="outline"
                  class="max-sm:min-h-11 pointer-coarse:min-h-11"
                  onClick={props.row.reviewResult}
                >
                  View result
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
