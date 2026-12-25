import { AgentGlyph } from "@/features/tabs/tabPresentation";
import { Checkbox } from "@/ui/checkbox";
import { type Element, For, Show } from "solid-js";
import { CARD, FieldLabel } from "../form";
import { PRESETS, type ToolTarget } from "./tools";
import type { View } from "./mcpTools";

export function PresetList(props: { onView: (view: View) => void }) {
  const choice = (label: string, about: string, needs: string, next: View) => (
    <li>
      <button
        type="button"
        class="flex w-full flex-col gap-0.5 px-3 py-2 text-left outline-none hover:bg-muted/50 focus-visible:ring-3 focus-visible:ring-ring/30"
        onClick={() => props.onView(next)}
      >
        <span class="text-xs font-medium">{label}</span>
        <span class="text-[11px] text-muted-foreground">
          {about} {needs}
        </span>
      </button>
    </li>
  );
  return (
    <ul class={CARD}>
      <For each={PRESETS}>
        {(preset) =>
          choice(preset.label, preset.about, preset.needs, {
            kind: "preset",
            preset,
          })
        }
      </For>
      {choice(
        "Custom",
        "Any other tool, also called an MCP server.",
        "Needs its command or its address.",
        { kind: "custom" },
      )}
    </ul>
  );
}

export function CheckRow(props: {
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
  icon?: Element;
  label: string;
  detail?: string;
  mono?: boolean;
}) {
  return (
    // biome-ignore lint/a11y/noLabelWithoutControl: Checkbox is the control.
    <label class="flex min-h-11 items-center gap-2.5 px-3 py-1.5">
      <Checkbox
        checked={props.checked}
        disabled={props.disabled}
        onCheckedChange={props.onChange}
        aria-label={props.label}
      />
      {props.icon}
      <span class="flex min-w-0 flex-1 flex-col gap-0.5">
        <span
          class={[
            "text-xs font-medium break-words",
            props.disabled && "text-muted-foreground",
          ]}
        >
          {props.label}
        </span>
        <Show when={props.detail}>
          <span
            class={[
              "text-[11px] break-words text-muted-foreground",
              props.mono && "font-mono",
            ]}
          >
            {props.detail}
          </span>
        </Show>
      </span>
    </label>
  );
}

export function AgentList(props: {
  targets: ToolTarget[];
  reason: (target: ToolTarget) => string;
  ticked: (target: ToolTarget) => boolean;
  onTick: (id: string, on: boolean) => void;
}) {
  return (
    <fieldset class="flex min-w-0 flex-col gap-1">
      <legend class="mb-1">
        <FieldLabel>Agents that get it</FieldLabel>
      </legend>
      <div class={CARD}>
        <For each={props.targets} keyed={(target) => target.id}>
          {(target) => (
            <CheckRow
              checked={props.ticked(target())}
              disabled={!!props.reason(target())}
              onChange={(on) => props.onTick(target().id, on)}
              icon={<AgentGlyph agent={target().icon} size={14} />}
              label={target().label}
              detail={props.reason(target()) || target().file?.file}
              mono={!props.reason(target())}
            />
          )}
        </For>
      </div>
    </fieldset>
  );
}
