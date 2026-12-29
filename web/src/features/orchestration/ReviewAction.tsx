import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { TaskReview } from "./taskReviews";

/** The main action of a task whose report the Coordinator has not reviewed. */
export function ReviewAction(props: { review?: TaskReview }) {
  return (
    <Show when={props.review}>
      {(review) => (
        <>
          <Show when={review().note}>
            <span role="status" class="w-full break-words text-koma-dim">{review().note}</span>
          </Show>
          <Show when={review().ask}>
            <Button size="sm" class="max-sm:min-h-11 pointer-coarse:min-h-11" disabled={review().busy} onClick={() => review().ask?.()}>
              Continue with Coordinator
            </Button>
          </Show>
        </>
      )}
    </Show>
  );
}
