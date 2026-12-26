import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import { text, lines, envText, parseEnv, summary } from "./mcpTools";
import { Checkbox } from "@/ui/checkbox";
import { type Element, For, Show, createSignal } from "solid-js";
import { CARD, FieldLabel, Field } from "../SettingsForm";
import { fileLabel, type ToolEntry, type ToolTarget } from "./tools";

export function CheckRow(props: {
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
  icon?: Element;
  label: string;
  detail?: string;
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
        <span class="text-xs font-medium break-words">{props.label}</span>
        <span class="text-[11px] break-words text-muted-foreground">
          {props.detail}
        </span>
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
              detail={[fileLabel(target().file), props.reason(target())].join(
                " ",
              )}
            />
          )}
        </For>
      </div>
    </fieldset>
  );
}

export function WritePreview(props: {
  targets: ToolTarget[];
  steps: string[];
  entryFor: (id: string) => ToolEntry;
}) {
  const commands = () => {
    const lines = new Set<string>();
    for (const target of props.targets) {
      const entry = props.entryFor(target.id);
      if (entry.group != null) lines.add(summary(entry));
      else if (entry.url) lines.add(text(entry.url));
      else if (entry.command) {
        const args = Array.isArray(entry.args) ? entry.args : [];
        lines.add(
          [entry.command, ...args.map((arg) => JSON.stringify(arg))].join(" "),
        );
        if (entry.command === "npx")
          lines.add(
            "npm · Your agent may download and run this package. Requires Node and npm.",
          );
        else lines.add("Requires the executable on this computer.");
      }
    }
    return [...lines].join("\n");
  };
  return (
    <Show when={props.targets.length}>
      <div class="flex flex-col gap-2 text-[11px] break-words">
        <code class="whitespace-pre-wrap">{commands()}</code>
        <p class="whitespace-pre-line text-muted-foreground">
          {props.steps.join("\n")}
        </p>
      </div>
    </Show>
  );
}

export function ToolFields(props: {
  entry: ToolEntry;
  original?: ToolEntry;
  onSwitch: () => void;
  patch: (key: string, value: unknown) => void;
}) {
  const [mode, setMode] = createSignal(props.original?.transport === "http");
  const remote = () =>
    props.entry.url ? true : props.entry.command ? false : mode();
  const switchMode = (url: boolean) => {
    props.onSwitch();
    setMode(url);
  };
  return (
    <>
      <Show when={!props.original}>
        <fieldset class="flex gap-4" aria-label="Transport">
          <For each={["Command", "URL"]}>
            {(label) => (
              <label class="flex items-center gap-1.5">
                <input
                  type="radio"
                  name="transport"
                  checked={remote() === (label === "URL")}
                  onChange={() => switchMode(label === "URL")}
                />
                {label} mode
              </label>
            )}
          </For>
        </fieldset>
      </Show>
      <Field label={remote() ? "Or its address (URL)" : "Command"}>
        <Input
          class="font-mono"
          placeholder={remote() ? "https://" : "npx"}
          value={text(remote() ? props.entry.url : props.entry.command)}
          onInput={(event) =>
            props.patch(remote() ? "url" : "command", event.currentTarget.value)
          }
        />
      </Field>
      <details>
        <summary class="cursor-pointer">Advanced</summary>
        <div class="mt-2 flex flex-col gap-2">
          <Show when={!remote()}>
            <Field label="Arguments (one per line)">
              <Textarea
                class="font-mono"
                value={
                  Array.isArray(props.entry.args)
                    ? props.entry.args.join("\n")
                    : ""
                }
                onChange={(event) =>
                  props.patch("args", lines(event.currentTarget.value))
                }
              />
            </Field>
          </Show>
          <Field
            label={
              remote()
                ? "Headers (KEY=VALUE per line)"
                : "Environment (KEY=VALUE per line)"
            }
          >
            <Textarea
              class="font-mono"
              value={envText(remote() ? props.entry.headers : props.entry.env)}
              onChange={(event) =>
                props.patch(
                  remote() ? "headers" : "env",
                  parseEnv(event.currentTarget.value),
                )
              }
            />
          </Field>
          <p>
            Claude $&#123;KEY&#125;, Freebuff $KEY, OpenCode
            &#123;env:KEY&#125;.
          </p>
        </div>
      </details>
    </>
  );
}
