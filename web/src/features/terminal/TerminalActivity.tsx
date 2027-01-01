import { Progress } from "@/ui/progress";
import { Show } from "solid-js";
import type { TerminalActivityState } from "./lib/terminalActivity";

export function TerminalActivity(props: {
  activity: TerminalActivityState;
  focused: boolean;
}) {
  const activity = props.activity;
  return (
    <div class="pointer-events-none absolute right-2 top-2 z-10 max-w-[75%] text-xs">
      <Show when={activity.note() || activity.title()}>
        <div
          role={props.focused && activity.note() ? "status" : undefined}
          class="truncate rounded bg-popover px-2 py-1 text-popover-foreground"
        >
          <span class="text-muted-foreground">Terminal · </span>
          <bdi>{activity.note() || activity.title()}</bdi>
        </div>
      </Show>
      <Show when={activity.progress()}>
        {(item) => (
          <div class="ml-auto w-32 rounded bg-popover px-2 py-1 text-popover-foreground">
            <span class="capitalize">{item().state}</span>
            {item().percent !== null && ` ${item().percent}%`}
            <Progress
              class="mt-1 h-1"
              aria-label="Terminal progress"
              value={item().percent}
            />
          </div>
        )}
      </Show>
    </div>
  );
}
