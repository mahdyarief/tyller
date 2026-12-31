import { Icon } from "@/ui/icon";
import { Alert02Icon, CancelCircleIcon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";

export type Diagnostics = { errors: number; warnings: number };

export function DiagnosticsBadge(props: {
  counts?: Diagnostics;
  onOpen?: () => void;
}) {
  const counts = () => props.counts;
  return (
    <Show
      when={
        counts() &&
        ((counts()?.errors ?? 0) > 0 || (counts()?.warnings ?? 0) > 0)
      }
    >
      <button
        type="button"
        onClick={() => props.onOpen?.()}
        data-leaves-status=""
        aria-label="Open problems panel"
        class="tyller-pill-in flex shrink-0 cursor-pointer items-center gap-2 rounded-md text-[11px] font-medium tabular-nums outline-none transition-colors hover:bg-foreground/[0.06] focus-visible:ring-1 focus-visible:ring-primary/40"
      >
        <Show when={(counts()?.errors ?? 0) > 0}>
          <span class="flex items-center gap-0.5 text-destructive">
            <Icon icon={CancelCircleIcon} size={12} strokeWidth={2} />
            {counts()?.errors}
          </span>
        </Show>
        <Show when={(counts()?.warnings ?? 0) > 0}>
          <span class="flex items-center gap-0.5 text-amber-700 dark:text-amber-400">
            <Icon icon={Alert02Icon} size={12} strokeWidth={2} />
            {counts()?.warnings}
          </span>
        </Show>
      </button>
    </Show>
  );
}
