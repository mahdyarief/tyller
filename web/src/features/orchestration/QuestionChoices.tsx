import { Button } from "@/ui/button";
import { For, Show } from "solid-js";
import type { Run } from "./WorkerPanel";

export default function QuestionChoices(props: {
  run: Run;
  disabled: boolean;
  answer: (choice: string) => void;
}) {
  return (
    <Show when={props.run.questionRevision !== undefined}>
      <p class="text-koma-dim">
        Reply in the inbox. This grants no permissions.
      </p>
      <div class="flex min-w-0 flex-col gap-2 sm:flex-row sm:flex-wrap">
        <For each={props.run.choices}>
          {(choice, index) => (
            <Button
              type="button"
              variant="outline"
              class="max-w-full"
              title={choice}
              disabled={props.disabled}
              onClick={() => props.answer(choice)}
            >
              <span class="truncate">{choice}</span>
              {index() === props.run.suggestedIndex ? " (suggested)" : ""}
            </Button>
          )}
        </For>
      </div>
    </Show>
  );
}
