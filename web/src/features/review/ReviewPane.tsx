import { Loading, lazy, Show } from "solid-js";
import { reviewPull, selectReviewPull } from "./pullSelection";
import type { ReviewPaneProps } from "./reviewState";
import { LocalReviewPane } from "./LocalReviewPane";

const ItemView = lazy(() => import("@/features/github/ItemView"), {
  export: "ItemView",
});

export const VIEWS = [
  ["turn", "Turn", "What one agent turn changed"],
  ["new", "New", "Everything since you last marked it reviewed"],
  ["uncommitted", "Uncommitted", "Everything not committed yet"],
  ["branch", "Branch", "Everything this branch changed"],
] as const;

export function ReviewPane(props: ReviewPaneProps) {
  const target = () => {
    const pull = reviewPull();
    return pull?.folder === props.repoRoot &&
      (!props.workspace || props.workspace.kind === "local")
      ? pull
      : undefined;
  };
  return (
    <Show when={target()} keyed fallback={<LocalReviewPane {...props} />}>
      {(pull) => (
        <Show when={props.visible}>
          <Loading>
            <ItemView item={pull} onClose={() => selectReviewPull(undefined)} />
          </Loading>
        </Show>
      )}
    </Show>
  );
}

export { kept } from "./reviewState";
