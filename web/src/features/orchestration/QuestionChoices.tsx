import { OptionList } from "@/ui/option-list";
import { Show } from "solid-js";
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
      <Show when={props.run.choices?.length ? props.run.choices : undefined}>
        {(choices) => (
          <OptionList
            label="Answers"
            options={choices().map((label, index) => ({ label, recommended: index === props.run.suggestedIndex }))}
            disabled={props.disabled}
            onAnswer={(index) => props.answer(choices()[index])}
          />
        )}
      </Show>
    </Show>
  );
}
