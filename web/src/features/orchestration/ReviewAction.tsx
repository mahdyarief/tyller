import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { TaskReview } from "./taskReviews";

/** Why a task is held, with the one action that ends it. */
export function ReviewAction(props: { review?: TaskReview }) {
  return (
    <Show when={props.review}>
      {(review) => (
        <>
          <Show when={review().note}>
            <span role="status" class="w-full break-words text-koma-dim">{review().note}</span>
          </Show>
          <Show when={review().ask}>
            <Button size="sm" disabled={review().busy} onClick={() => review().ask?.()}>
              {review().label ?? "Continue with Coordinator"}
            </Button>
          </Show>
        </>
      )}
    </Show>
  );
}
