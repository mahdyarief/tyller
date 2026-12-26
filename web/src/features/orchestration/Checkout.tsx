import { Show } from "solid-js";
import type { CheckoutSummary } from "./workerSessionModel";

export default function Checkout(props: { value?: CheckoutSummary }) {
  return (
    <Show when={props.value}>
      {(value) => (
        <div class="flex min-w-0 flex-col gap-0.5 text-xs leading-4">
          <div class="flex min-w-0 flex-wrap items-baseline gap-x-2">
            <strong>Task #{value().task}</strong>
            <Show when={value().state === "bound"}><span>Bound</span></Show>
            <Show when={value().branch} fallback={<span>Shared folder · Workers edit the same files</span>}>
              <span class="text-koma-dim">Worktree</span>
              <code class="break-all">{value().branch}</code>
              <span class="break-all text-koma-dim" title={value().base ?? undefined}>
                Base {value().base?.slice(0, 10)} · {value().integrationRef?.replace(/^refs\/heads\//, "")}
              </span>
            </Show>
          </div>
          <code class="select-text break-all text-koma-dim">{value().path}</code>
          <Show when={value().dirty}>
            <span class="text-amber-600 dark:text-amber-400">Uncommitted changes stay in the Space folder.</span>
          </Show>
        </div>
      )}
    </Show>
  );
}
