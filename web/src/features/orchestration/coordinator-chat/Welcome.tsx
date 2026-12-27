import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { BotIcon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";

export function Welcome(props: {
  ready: boolean;
  examples: boolean;
  fill: (text: string) => void;
}) {
  return (
    <div class="mx-auto flex min-h-full max-w-2xl flex-col items-center justify-center gap-3 py-6 text-center">
      <span class="rounded-xl bg-primary p-2.5 text-primary-foreground">
        <Icon icon={BotIcon} size={24} />
      </span>
      <strong class="text-xs font-semibold tracking-tight">
        {props.ready ? "What should we work on?" : "Coordinator"}
      </strong>
      <Show when={props.ready}>
        <p class="text-xs text-koma-dim">Ask a question or give me a task. I’ll ask before starting a worker.</p>
        <Show when={props.examples}>
          <div class="flex flex-wrap justify-center gap-2">
            <For each={["Summarize recent changes", "Plan a small change"]}>
              {(text) => <Button variant="outline" class="max-sm:min-h-11" onClick={() => props.fill(text)}>{text}</Button>}
            </For>
          </div>
        </Show>
      </Show>
    </div>
  );
}
