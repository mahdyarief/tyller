import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { SettingSelect } from "./SettingSelect";
import { createSettingChoice } from "./settingChoice";

const CHOICES = [
  { value: "show", label: "Show and go on" },
  { value: "ask", label: "Approve plan first" },
] as const;
type Choice = (typeof CHOICES)[number]["value"];

/** Whether the workers of a feature wait until the owner has approved its plan. */
export function PlanApproval(props: {
  first?: boolean;
  canChange?: boolean;
  onChange: (first: boolean) => Promise<void>;
}): JSX.Element {
  const choice = createSettingChoice<Choice>({
    saved: () => (props.first ? "ask" : "show"),
    fallback: "show",
    canChange: () => props.canChange,
    save: (next) => props.onChange(next === "ask"),
  });
  return (
    <Show when={props.first !== undefined}>
      <SettingSelect
        label="Plan approval"
        value={choice.value()}
        options={CHOICES}
        disabled={choice.disabled()}
        onChange={choice.change}
        note={choice.value() === "ask"
          ? "The plan of a new feature waits for your answer before its workers start."
          : "You see the plan of a new feature on its task, and the work goes on."}
        error={choice.error()}
      />
    </Show>
  );
}
