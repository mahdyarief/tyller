import { Disclosure } from "@/ui/disclosure";
import { Show } from "solid-js";
import Checkout from "./Checkout";
import type { createTaskItemRow } from "./taskItemRowState";
import type { CheckoutSummary } from "./workerSessionModel";

function checkoutLabel(value: CheckoutSummary, task: number) {
  const last = value.history?.at(-1);
  let label = value.branch ? "Worktree" : "Shared folder";
  if (last) label = last.removed ? "Worktree removed" : "Worktree retained";
  const owner = task !== value.task && `Task #${value.task}`;
  return [
    label,
    owner,
    value.dirty && "Uncommitted changes",
    value.lowDisk && "Low disk space",
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The latest cleanup receipt describes the checkout, separately from the task outcome. */
export function TaskCheckout(props: {
  row: ReturnType<typeof createTaskItemRow>;
  opened?: boolean;
}) {
  const { task, session } = props.row;
  /** A closed card names its checkout only for something to look after. */
  const checkout = () => {
    const value = props.row.checkout();
    return props.opened || value?.dirty || value?.lowDisk ? value : undefined;
  };
  return (
    <Show when={checkout()}>
      {(value) => (
        <Disclosure
          class="min-w-0 text-koma-dim wrap-anywhere"
          open={!!(props.opened && (value().dirty || value().lowDisk))}
          summary={checkoutLabel(value(), task().id)}
        >
          <div class="pl-5">
            <Checkout session={session} value={value()} />
          </div>
        </Disclosure>
      )}
    </Show>
  );
}
