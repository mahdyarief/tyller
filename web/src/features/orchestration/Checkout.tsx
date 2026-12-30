import { Button } from "@/ui/button";
import { Show } from "solid-js";
import { PathText } from "./PathText";
import type { WorkerSession } from "./workerSession";
import type { CheckoutSummary } from "./workerSessionModel";

export default function Checkout(props: {
  value?: CheckoutSummary;
  session?: WorkerSession;
}) {
  return (
    <Show when={props.value}>
      {(value) => (
        <div class="flex min-w-0 flex-col gap-0.5 text-xs leading-4">
          <div class="flex min-w-0 flex-wrap items-baseline gap-x-2">
            <Show when={!props.session}>
              <strong>Task #{value().task}</strong>
            </Show>
            <Show when={value().approvedAutomatically}>
              <span>Approved automatically</span>
            </Show>
            <Show when={value().state === "bound"}>
              <span>Bound</span>
            </Show>
            <Show
              when={value().branch}
              fallback={
                <span>
                  {props.session ? "" : "Shared folder · "}Workers edit the same
                  files
                </span>
              }
            >
              <span class="text-koma-dim">Worktree</span>
              <code class="break-all">{value().branch}</code>
              <span
                class="break-all text-koma-dim"
                title={value().base ?? undefined}
              >
                Base {value().base?.slice(0, 10)} ·{" "}
                {value().integrationRef?.replace(/^refs\/heads\//, "")}
              </span>
            </Show>
          </div>
          <Show
            when={props.session}
            fallback={
              <code class="select-text break-all text-koma-dim">
                {value().path}
              </code>
            }
          >
            <p>
              <PathText path={value().path} />
            </p>
          </Show>
          <Show when={value().lowDisk && value().state === "review"}>
            <span role="alert" class="text-amber-600 dark:text-amber-400">
              Less than 1 GiB free on the worktree drive.
            </span>
          </Show>
          <Show when={value().history?.at(-1)}>
            {(receipt) => (
              <span role="status" class="wrap-anywhere">
                Last cleanup ·{" "}
                {receipt().reason.replace(
                  "The task is still open.",
                  `Task #${value().task} was open at that time.`,
                )}
              </span>
            )}
          </Show>
          <Show when={props.session?.catalog()?.canManage && value().pin}>
            {(pin) => (
              <Button
                size="sm"
                variant="outline"
                class="self-start"
                disabled={props.session?.busy()}
                onClick={() =>
                  props.session?.act({
                    kind: "pinWorktree",
                    ...pin(),
                    pinned: !pin().pinned,
                  })
                }
              >
                {pin().pinned ? "Unpin worktree" : "Pin worktree"}
              </Button>
            )}
          </Show>
          <Show when={value().dirty}>
            <span class="text-amber-600 dark:text-amber-400">
              Uncommitted changes stay in the Space folder.
            </span>
          </Show>
        </div>
      )}
    </Show>
  );
}
