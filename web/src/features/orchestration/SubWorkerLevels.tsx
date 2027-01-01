import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { SettingSelect } from "./SettingSelect";
import { createSettingChoice } from "./settingChoice";

const LEVELS = [
  { value: "0", label: "Off" },
  { value: "1", label: "1 level" },
  { value: "2", label: "2 levels" },
  { value: "3", label: "3 levels" },
] as const;
type Level = (typeof LEVELS)[number]["value"];

/** How many levels of workers may stand below the Coordinator's own workers. */
export function SubWorkerLevels(props: {
  levels?: number;
  canChange?: boolean;
  onChange: (levels: number) => Promise<void>;
}): JSX.Element {
  const choice = createSettingChoice<Level>({
    saved: () => LEVELS.find(({ value }) => value === String(props.levels))?.value,
    fallback: "0",
    canChange: () => props.canChange,
    save: (next) => props.onChange(Number(next)),
  });
  return (
    <Show when={props.levels !== undefined}>
      <SettingSelect
        label="Sub-worker levels"
        value={choice.value()}
        options={LEVELS}
        disabled={choice.disabled()}
        onChange={choice.change}
        note={choice.value() === "0"
          ? "Only the Coordinator starts workers."
          : "Workers may start workers for parts of their own task. Worker approval and the limit of 4 stay the same."}
        error={choice.error()}
      />
    </Show>
  );
}
