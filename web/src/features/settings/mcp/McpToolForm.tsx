import { checkAgentCommand } from "@/features/agents";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import { createEffect, createSignal, For, Show } from "solid-js";
import { DIALOG_ACTIONS, Field, SettingsError } from "../form";
import { changedFields, hasHidden, nextSteps, parseTool, sharedPart, type ToolChange, type ToolEntry, type ToolTarget, withoutWindow } from "./tools";
import { NAME, text, summary, pretty, lines, envText, parseEnv } from "./mcpTools";
import type { View } from "./mcpTools";
import { AgentList, CheckRow } from "./McpToolLists";

export function ToolForm(props: {
  view: Exclude<View, { kind: "pick" }>;
  targets: ToolTarget[];
  headless: boolean;
  onView: (view: View | undefined) => void;
  onSave: (
    changes: ToolChange[],
    next: string[],
  ) => Promise<string | undefined>;
}) {
  // The parent makes a new form for each view.
  const view = props.view;
  const row = "row" in view ? view.row : undefined;
  const preset = view.kind === "preset" ? view.preset : undefined;
  const adding = view.kind === "preset" || view.kind === "custom";
  const [name, setName] = createSignal(row?.name ?? preset?.name ?? "");
  const [entry, setEntry] = createSignal<ToolEntry>(row?.entry ?? {});
  const [jsonError, setJsonError] = createSignal("");
  const [noWindow, setNoWindow] = createSignal(props.headless);
  const [found, setFound] = createSignal<string[]>([]);
  // What the person changed; the rest follows from what is on the computer.
  const [ticks, setTicks] = createSignal<Record<string, boolean>>({});
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");

  if (adding)
    createEffect(
      () => props.targets,
      (targets) => {
        for (const { id, commands } of targets)
          for (const command of commands)
            void checkAgentCommand(command, { kind: "local" }).then((there) => {
              if (there) setFound((ids) => [...ids, id]);
            });
      },
    );

  const entryFor = (id: string) => {
    if (!preset) return row ? sharedPart(entry()) : entry();
    const made = preset.entry(id);
    return preset.window && props.headless && noWindow()
      ? withoutWindow(made)
      : made;
  };
  const has = (id: string) => row?.agents.includes(id) ?? false;
  /** Why an agent cannot be chosen. */
  const reason = (target: ToolTarget) => {
    if (!target.file) return "Tyller knows no project file for its tools";
    if (target.file.error) return "Its file cannot be read";
    if (has(target.id)) return "";
    if (target.file.servers?.[name().trim()])
      return row ? `Has another ${name()}` : "Already has it";
    if (target.id === "freebuff" && entryFor(target.id).url)
      return "Takes only tools that start with a command";
    if (row && hasHidden(sharedPart(row.entry)))
      return "Has hidden values: add it to this agent with Add tool";
    return "";
  };
  const ticked = (target: ToolTarget) =>
    !reason(target) &&
    (ticks()[target.id] ??
      (row ? has(target.id) : found().includes(target.id)));

  const changes = (): ToolChange[] => {
    const key = name().trim();
    return props.targets.flatMap((target): ToolChange[] => {
      const base = { agent: target.id, revision: target.file?.revision };
      const set = { ...base, set: { [key]: entryFor(target.id) } };
      const remove = { ...base, remove: [key] };
      if (view.kind === "remove") return has(target.id) ? [remove] : [];
      if (view.kind === "edit")
        return has(target.id) && changedFields(view.row.entry, entry()).length
          ? [{ ...base, set: { [key]: entry() } }]
          : [];
      if (ticked(target) === has(target.id)) return [];
      return [has(target.id) ? remove : set];
    });
  };
  const fileNames = (list: ToolChange[]) =>
    list
      .map((change) => props.targets.find((t) => t.id === change.agent))
      .map((target) => target?.file?.file)
      .join(", ");
  /** What will be written, in one line per kind of change. */
  const plan = () => {
    const set = changes().filter((change) => change.set);
    const remove = changes().filter((change) => change.remove);
    const out: string[] = [];
    if (set.length && view.kind === "edit")
      out.push(
        `Changes ${changedFields(view.row.entry, entry()).join(", ")} in ${fileNames(set)}.`,
      );
    else if (set.length)
      out.push(`Adds ${name().trim()} to ${fileNames(set)}.`);
    if (remove.length) out.push(`Removes ${name()} from ${fileNames(remove)}.`);
    return out;
  };
  const nameError = () =>
    view.kind === "custom" && name().trim() && !NAME.test(name().trim())
      ? "Use letters, digits, - and _ in the name."
      : "";
  const ready = () =>
    !saving() &&
    !jsonError() &&
    !nameError() &&
    changes().length > 0 &&
    !!name().trim() &&
    (view.kind === "remove" ||
      view.kind === "agents" ||
      !!preset ||
      !!text(entry().command).trim() ||
      !!text(entry().url).trim());

  async function submit() {
    if (!ready()) return;
    const list = changes();
    const changed = props.targets.filter((target) =>
      list.some((change) => change.agent === target.id && change.set),
    );
    setSaving(true);
    setError("");
    const problem = await props.onSave(
      list,
      nextSteps(name().trim(), entryFor(""), changed, !preset),
    );
    // Without a problem the dialog is gone.
    if (problem) {
      setError(problem);
      setSaving(false);
    }
  }

  function patch(key: string, value: unknown) {
    const next = { ...entry() };
    const empty =
      !value || (typeof value === "object" && !Object.keys(value).length);
    if (empty) delete next[key];
    else next[key] = value;
    setEntry(next);
    setJsonError("");
  }

  function onJson(value: string) {
    const parsed = parseTool(value);
    if (typeof parsed === "string") {
      setJsonError(parsed);
      return;
    }
    setJsonError("");
    setEntry(parsed.entry);
    if (parsed.name && view.kind === "custom") setName(parsed.name);
  }

  const close = () => props.onView(undefined);
  return (
    <form
      class="flex min-w-0 flex-col gap-3 text-xs"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <Show when={preset}>
        {(shown) => (
          <p class="text-[11px] text-muted-foreground">
            {shown().about} {shown().needs}
          </p>
        )}
      </Show>
      <Show when={view.kind === "custom"}>
        <Field label="Name">
          <Input
            value={name()}
            aria-invalid={nameError() ? "true" : undefined}
            onInput={(event) => setName(event.currentTarget.value)}
          />
        </Field>
        <SettingsError message={nameError()} />
      </Show>
      <Show when={view.kind === "custom" || view.kind === "edit"}>
        <ToolFields entry={entry()} patch={patch} />
        <details>
          <summary class="cursor-pointer text-[11px] text-muted-foreground select-none">
            JSON
          </summary>
          <Textarea
            class="mt-1 max-h-60 font-mono"
            aria-label="Tool as JSON"
            value={pretty(entry())}
            onChange={(event) => onJson(event.currentTarget.value)}
          />
        </details>
        <SettingsError message={jsonError()} />
      </Show>
      <Show when={adding || view.kind === "agents"}>
        <AgentList
          targets={props.targets}
          reason={reason}
          ticked={ticked}
          onTick={(id, on) => setTicks((now) => ({ ...now, [id]: on }))}
        />
      </Show>
      <Show when={preset?.window && props.headless}>
        <CheckRow
          checked={noWindow()}
          onChange={setNoWindow}
          label="Work without a window"
          detail="This computer has no screen."
        />
      </Show>
      <div class="text-[11px] break-words text-muted-foreground">
        <For each={plan()} fallback={<p>Nothing to change yet.</p>}>
          {(line) => <p>{line}</p>}
        </For>
      </div>
      <SettingsError message={error()} />
      <div class={DIALOG_ACTIONS}>
        <Show
          when={adding}
          fallback={
            <Button type="button" variant="outline" onClick={close}>
              Cancel
            </Button>
          }
        >
          <Button
            type="button"
            variant="outline"
            onClick={() => props.onView({ kind: "pick" })}
          >
            Back
          </Button>
        </Show>
        <Button
          type="submit"
          variant={view.kind === "remove" ? "destructive" : "default"}
          disabled={!ready()}
        >
          {saving()
            ? "Saving…"
            : view.kind === "remove"
              ? "Remove"
              : adding
                ? "Add"
                : "Save"}
        </Button>
      </div>
    </form>
  );
}

function ToolFields(props: {
  entry: ToolEntry;
  patch: (key: string, value: unknown) => void;
}) {
  return (
    <>
      <Field label="Command">
        <Input
          class="font-mono"
          placeholder="npx"
          value={text(props.entry.command)}
          onInput={(event) => props.patch("command", event.currentTarget.value)}
        />
      </Field>
      <Field label="Arguments (one per line)">
        <Textarea
          class="font-mono"
          value={
            Array.isArray(props.entry.args) ? props.entry.args.join("\n") : ""
          }
          onChange={(event) =>
            props.patch("args", lines(event.currentTarget.value))
          }
        />
      </Field>
      <Field label="Or its address (URL)">
        <Input
          class="font-mono"
          placeholder="https://"
          value={text(props.entry.url)}
          onInput={(event) => props.patch("url", event.currentTarget.value)}
        />
      </Field>
      <Field label="Environment (KEY=VALUE per line)">
        <Textarea
          class="font-mono"
          value={envText(props.entry.env)}
          onChange={(event) =>
            props.patch("env", parseEnv(event.currentTarget.value))
          }
        />
      </Field>
      <p class="text-[11px] text-muted-foreground">
        Values are saved as plain text in the project. For a key, name a
        variable instead: <code class="font-mono">$&#123;KEY&#125;</code> for
        Claude, <code class="font-mono">$KEY</code> for Freebuff,{" "}
        <code class="font-mono">&#123;env:KEY&#125;</code> for OpenCode.
      </p>
    </>
  );
}
