import { Checkbox } from "@/ui/checkbox";
import { Disclosure } from "@/ui/disclosure";
import { Input } from "@/ui/input";
import { Radio } from "@/ui/radio";
import { Textarea } from "@/ui/textarea";
import { createSignal, type Element, For, Show } from "solid-js";
import { Field } from "../SettingsForm";
import { envText, lines, parseEnv, summary, text } from "./mcpTools";
import type { ToolEntry } from "./tools";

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
    <label class="flex min-h-11 items-center gap-2 px-3 py-1">
      <Checkbox
        checked={props.checked}
        disabled={props.disabled}
        onCheckedChange={props.onChange}
        aria-label={props.label}
      />
      {props.icon}
      <span class="min-w-0 break-words">
        {props.label}
        <span class="block text-xs text-muted-foreground">{props.detail}</span>
      </span>
    </label>
  );
}

export function preview(entry: ToolEntry) {
  if (entry.group != null) return summary(entry);
  if (entry.url) return text(entry.url);
  const args = Array.isArray(entry.args) ? entry.args : [];
  const command = [
    entry.command,
    ...args.map((arg) => JSON.stringify(arg)),
  ].join(" ");
  return entry.command === "npx"
    ? `${command}\nnpm may download and run this package.`
    : command;
}

export function ToolFields(props: {
  entry: ToolEntry;
  original?: ToolEntry;
  onSwitch: () => void;
  patch: (key: string, value: unknown) => void;
}) {
  const [mode, setMode] = createSignal(
    !!props.original && props.original.transport !== "stdio",
  );
  const remote = () => !!props.entry.url || (!props.entry.command && mode());
  const main = () => (remote() ? "url" : "command");
  const map = () => (remote() ? "headers" : "env");
  return (
    <>
      {!props.original && (
        <fieldset class="flex gap-4" aria-label="Transport">
          <For each={["Command", "URL"]}>
            {(label) => (
              <label class="flex items-center gap-2">
                <Radio
                  name="transport"
                  checked={remote() === (label === "URL")}
                  onChange={() => {
                    props.onSwitch();
                    setMode(label === "URL");
                  }}
                />
                {label} mode
              </label>
            )}
          </For>
        </fieldset>
      )}
      <Field label={remote() ? "Or its address (URL)" : "Command"}>
        <Input
          class="font-mono"
          placeholder={remote() ? "https://" : "npx"}
          value={text(props.entry[main()])}
          onInput={(event) => props.patch(main(), event.currentTarget.value)}
        />
      </Field>
      <Disclosure class="space-y-2" summary="Advanced">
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
          label={`${remote() ? "Headers" : "Environment"} (KEY=VALUE per line)`}
        >
          <Textarea
            class="font-mono"
            value={envText(props.entry[map()])}
            onChange={(event) =>
              props.patch(map(), parseEnv(event.currentTarget.value))
            }
          />
        </Field>
        <p>
          Claude $&#123;KEY&#125;, Freebuff $KEY, OpenCode &#123;env:KEY&#125;.
        </p>
      </Disclosure>
    </>
  );
}
