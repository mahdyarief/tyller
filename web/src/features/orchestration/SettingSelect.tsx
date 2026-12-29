import { Select, type SelectOption } from "@/ui/select";
import { createUniqueId, type Element, Show } from "solid-js";

/** One choice of the Coordinator: its name, a dropdown, and what the choice means. */
export function SettingSelect<T extends string>(props: {
  label: string;
  value: T;
  options: readonly SelectOption<T>[];
  disabled?: boolean;
  onChange: (value: T) => void;
  note: Element;
  error?: string;
}) {
  const note = createUniqueId();
  return (
    <div class="flex min-w-0 flex-col gap-1">
      <div class="flex min-w-0 items-center gap-2">
        <span class="min-w-0 flex-1 font-medium">{props.label}</span>
        <Select
          label={props.label}
          class="min-w-34"
          describedBy={note}
          value={props.value}
          options={props.options}
          disabled={props.disabled}
          onChange={props.onChange}
        />
      </div>
      <p id={note} class="break-words text-[11px]/4 text-koma-dim">{props.note}</p>
      <Show when={props.error}>
        <p role="alert" class="select-text break-words text-destructive">
          {props.error}
        </p>
      </Show>
    </div>
  );
}
