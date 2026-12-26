import { checkAgentCommand } from "@/features/agents";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import { createEffect, createSignal, For, Show } from "solid-js";
import { DIALOG_ACTIONS, Field, SettingsError } from "../SettingsForm";
import {
  changedFields,
  nextSteps,
  parseTool,
  replaceFields,
  type ToolChange,
  type SaveResult,
  type ToolEntry,
  type ToolTarget,
  withoutWindow,
} from "./tools";
import { NAME, text, pretty, lines, envText, parseEnv } from "./mcpTools";
import type { View } from "./mcpTools";
import { AgentList, CheckRow } from "./McpToolLists";

export function ToolForm(props: {
  view: Exclude<View, { kind: "pick" }>;
  targets: ToolTarget[];
  results: SaveResult[];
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
  const [entry, setEntry] = createSignal<ToolEntry>({});
  const [cleared, setCleared] = createSignal<string[]>([]);
  const [keepAuthorization, setKeepAuthorization] = createSignal(false);
  const [allowShared, setAllowShared] = createSignal(false);
  const [jsonError, setJsonError] = createSignal("");
  const [noWindow, setNoWindow] = createSignal(props.headless);
  const [found, setFound] = createSignal<string[]>([]);
  // What the person changed; the rest follows from what is on the computer.
  const [ticks, setTicks] = createSignal<Record<string, boolean>>({});
  const [review, setReview] = createSignal(false);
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
    if (!preset) return entry();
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
    if (
      target.id === "freebuff" &&
      (entryFor(target.id).url || row?.entry.transport === "http")
    )
      return "Takes only tools that start with a command";
    return "";
  };
  const ticked = (target: ToolTarget) =>
    !reason(target) &&
    (ticks()[target.id] ??
      (row ? has(target.id) : found().includes(target.id)));

  const changes = (): ToolChange[] => {
    const key = name().trim();
    return props.targets.flatMap((target): ToolChange[] => {
      const base = {
        v: 2 as const,
        agent: target.id,
        revision: target.file?.revision,
        ...(allowShared() ? { allowShared: true } : {}),
      };
      const remove = { ...base, remove: [key] };
      if (view.kind === "remove")
        return has(target.id) && target.file?.servers?.[key] ? [remove] : [];
      if (view.kind === "edit") {
        const fields = replaceFields(entry());
        for (const field of cleared()) fields[field] = { op: "clear" };
        if (
          !has(target.id) ||
          !target.file?.servers?.[key] ||
          !Object.keys(fields).length
        )
          return [];
        return [
          {
            ...base,
            set: {
              [key]: {
                fields,
                ...(keepAuthorization() ? { keepAuthorization: true } : {}),
              },
            },
          },
        ];
      }
      const source = props.targets.find((t) => t.id === row?.agents[0]);
      const revision = source?.file?.revision;
      if (row && (!source || !revision)) return [];
      const edit =
        row && source && revision
          ? { source: { agent: source.id, revision, name: key } }
          : { fields: replaceFields(entryFor(target.id)) };
      const set = { ...base, set: { [key]: edit } };
      if (
        ticked(target) === has(target.id) ||
        (has(target.id) && !target.file?.servers?.[key])
      )
        return [];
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
        `Changes ${[...changedFields({}, entry()), ...cleared()].join(", ")} in ${fileNames(set)}.`,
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
  const shared = () =>
    changes().some(
      (change) =>
        props.targets.find((t) => t.id === change.agent)?.file?.shared,
    );
  const ready = () =>
    !saving() &&
    !review() &&
    (!shared() || allowShared()) &&
    !jsonError() &&
    !nameError() &&
    changes().length > 0 &&
    !!name().trim() &&
    (view.kind === "remove" ||
      view.kind === "agents" ||
      view.kind === "edit" ||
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

    if (problem) {
      setError(problem);
      setReview(true);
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
    setCleared((fields) => fields.filter((field) => field !== key));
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
    setCleared([]);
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
        <Show when={view.kind === "edit"}>
          <p>
            Leave fields blank to keep existing values. Replace hidden arguments
            here or edit them in a local terminal.
          </p>
          <For
            each={
              Array.isArray(row?.entry.present)
                ? (row.entry.present as string[])
                : []
            }
          >
            {(field) => (
              <CheckRow
                label={`Clear ${field}`}
                checked={cleared().includes(field)}
                onChange={(on) => {
                  patch(field, undefined);
                  if (on) setCleared((fields) => [...fields, field]);
                }}
              />
            )}
          </For>
          <Show when={entry().url && row?.entry.transport === "http"}>
            <CheckRow
              checked={keepAuthorization()}
              onChange={setKeepAuthorization}
              label="Keep Authorization if the host changes"
              detail="This sends the existing credential to the new host."
            />
          </Show>
        </Show>
        <ToolFields entry={entry()} patch={patch} />
        <Show when={view.kind === "custom"}>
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
        </Show>
        <SettingsError message={jsonError()} />
      </Show>
      <Show when={view.kind === "agents"}>
        <p>
          Adding an agent copies the tool and its credentials on this computer.
        </p>
      </Show>
      <Show when={shared()}>
        <CheckRow
          checked={allowShared()}
          onChange={setAllowShared}
          label="Save to a shared file"
          detail="Other users may be able to read credentials in this file."
        />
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
      <Show when={review()}>
        <For each={props.results}>
          {(result) => (
            <p>
              {result.file} · {result.status}
            </p>
          )}
        </For>
        <Button
          type="button"
          variant="outline"
          disabled={!props.targets.some((t) => t.file?.revision)}
          onClick={() => {
            setAllowShared(false);
            setKeepAuthorization(false);
            setReview(false);
            setError("");
          }}
        >
          Review updated files
        </Button>
      </Show>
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
      <Field label="Headers (KEY=VALUE per line)">
        <Textarea
          class="font-mono"
          value={envText(props.entry.headers)}
          onChange={(event) =>
            props.patch("headers", parseEnv(event.currentTarget.value))
          }
        />
      </Field>
      <p class="text-[11px] text-muted-foreground">
        Prefer native sign-in or a variable reference. For a key, name a
        variable instead: <code class="font-mono">$&#123;KEY&#125;</code> for
        Claude, <code class="font-mono">$KEY</code> for Freebuff,{" "}
        <code class="font-mono">&#123;env:KEY&#125;</code> for OpenCode.
      </p>
    </>
  );
}
