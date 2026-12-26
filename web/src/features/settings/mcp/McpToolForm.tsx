import { checkAgentCommand } from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { CARD, DIALOG_ACTIONS, Field, SettingsError } from "../SettingsForm";
import {
  changedFields,
  fileLabel,
  incompatibility,
  present,
  nextStep,
  parseTool,
  replaceFields,
  type ToolChange,
  type SaveResult,
  type ToolEntry,
  type ToolTarget,
  withoutWindow,
} from "./tools";
import { NAME, draftError, resultText } from "./mcpTools";
import type { View } from "./mcpTools";
import { CheckRow, preview, ToolFields } from "./McpToolLists";

export function ToolForm(props: {
  view: Exclude<View, { kind: "pick" | "compare" }>;
  targets: ToolTarget[];
  results?: SaveResult[];
  headless: boolean;
  onView: (view: View | undefined) => void;
  onSave: (changes: ToolChange[], next: string) => Promise<string | undefined>;
}) {
  // The parent makes a new form for each view.
  const view = props.view;
  const row = "row" in view ? view.row : undefined;
  const preset = view.kind === "preset" ? view.preset : undefined;
  const adding = view.kind === "preset" || view.kind === "custom";
  const [name, setName] = createSignal(row?.name ?? preset?.name ?? "");
  const toolName = () => name().trim();
  const [entry, setEntry] = createSignal<ToolEntry>({});
  const [options, setOptions] = createSignal<Record<string, boolean>>({
    headless: true,
  });
  const [jsonError, setJsonError] = createSignal("");
  function resetConsent() {
    setOptions({
      ...options(),
      global: false,
      shared: false,
      authorization: false,
    });
  }
  const [ticks, setTicks] = createSignal<Record<string, boolean>>({});
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const copying = view.kind === "agents" || view.kind === "apply";
  const action = adding
    ? "Add"
    : view.kind === "apply"
      ? "Apply"
      : view.kind === "remove"
        ? "Remove"
        : "Save";

  if (adding)
    createEffect(
      () => props.targets,
      (targets) => {
        for (const { id, commands } of targets) {
          for (const command of commands) {
            void checkAgentCommand(command, { kind: "local" }).then((found) => {
              if (found) setTicks((current) => ({ [id]: true, ...current }));
            });
          }
        }
      },
    );

  const values = (target: ToolTarget) => {
    if (!preset) return row?.entry ?? entry();
    const made = preset.entry(target.id);
    return preset.window && props.headless && options().headless
      ? withoutWindow(made)
      : made;
  };
  const has = (id: string) => !!row?.agents.includes(id);
  /** Why an agent cannot be chosen. */
  const reason = (target: ToolTarget) => {
    const blocked = incompatibility(target, values(target));
    if (blocked) return blocked;
    if (view.kind === "apply") return has(target.id) ? "Same version" : "";
    if (!has(target.id) && target.file?.servers?.[toolName()])
      return row ? "Edit separately" : "Already has it";
    return "";
  };
  const ticked = (target: ToolTarget) =>
    !reason(target) &&
    (ticks()[target.id] ?? (view.kind !== "apply" && has(target.id)));

  const fields = row ? present(row.entry) : [];
  const cleared = () => fields.filter((field) => options()[field]);
  function change(target: ToolTarget): ToolChange | undefined {
    const { id, file } = target;
    if (!file || reason(target)) return;
    const key = toolName();
    const exists = has(id);
    const request: ToolChange = { v: 2, agent: id, revision: file.revision };
    if (file.scope === "global" && options().global) request.allowGlobal = true;
    if (file.shared && options().shared) request.allowShared = true;
    const current = file.servers?.[key];
    if (exists && !current) return;
    if (view.kind === "remove" || (view.kind === "agents" && !ticked(target))) {
      if (!exists) return;
      request.remove = [key];
    } else if (view.kind === "edit") {
      if (!exists) return;
      const fields = replaceFields(entry());
      for (const field of cleared()) fields[field] = { op: "clear" };
      if (!Object.keys(fields).length) return;
      request.set = { [key]: { fields } };
      if (options().authorization) request.set[key].keepAuthorization = true;
    } else {
      if (!ticked(target) || exists) return;
      if (!row)
        request.set = { [key]: { fields: replaceFields(values(target)) } };
      else {
        const source = props.targets.find((t) => t.id === row.agents[0])?.file;
        if (!source?.revision || source.servers?.[key] !== row.entry) return;
        const ref = {
          agent: source.agent,
          name: key,
          revision: source.revision,
        };
        request.set = {
          [key]: current ? { replaceVariant: ref } : { source: ref },
        };
      }
    }
    return request;
  }

  const writes = createMemo(() =>
    props.targets.flatMap((target) => {
      const request = change(target);
      return request ? [{ target, request }] : [];
    }),
  );
  const selected = () =>
    writes().flatMap(({ target, request }) => (request.set ? [target] : []));
  const plan = () => {
    const key = toolName();
    const actions: Record<string, string[]> = {};
    for (const { target, request } of writes()) {
      const action = !request.set
        ? `Removes ${key} from`
        : request.set[key].replaceVariant
          ? `Replaces ${key} in`
          : view.kind === "edit"
            ? `Changes ${changedFields(entry()).concat(cleared()).join(", ")} in`
            : `Adds ${key} to`;
      actions[action] ??= [];
      actions[action].push(target.file?.file ?? "");
    }
    return Object.entries(actions).map(
      ([action, files]) => `${action} ${files.join(", ")}.`,
    );
  };
  const nameError = () =>
    toolName() && !NAME.test(toolName()) ? "Use letters, digits, - and _." : "";
  const global = () =>
    writes().some(({ target }) => target.file?.scope === "global");
  const shared = () => writes().some(({ target }) => target.file?.shared);
  const invalid = () => nameError() || jsonError() || draftError(entry());
  const ready = () =>
    !saving() &&
    !error() &&
    (!global() || options().global) &&
    (!shared() || options().shared) &&
    !invalid() &&
    writes().length > 0 &&
    !!toolName() &&
    (view.kind !== "custom" || !!entry().command || !!entry().url);

  const steps = () =>
    selected()
      .map((target) => nextStep(toolName(), values(target), target))
      .join("\n");

  async function submit() {
    if (!ready()) return;
    setSaving(true);
    const problem = await props.onSave(
      writes().map((w) => w.request),
      steps(),
    );
    setError(problem ?? "");
    setSaving(false);
  }

  function update(next: ToolEntry) {
    resetConsent();
    setJsonError("");
    setEntry(next);
  }

  function patch(key: string, value: unknown) {
    const next = { ...entry() };
    if (!value || !Object.keys(value).length) delete next[key];
    else next[key] = value;
    update(next);
    setOptions({ ...options(), [key]: false });
  }

  function onJson(value: string) {
    const parsed = parseTool(value);
    if (typeof parsed === "string") return setJsonError(parsed);
    update(parsed.entry);
    if (parsed.name) setName(parsed.name);
  }

  function option(key: string, label: string, detail?: string) {
    return (
      <CheckRow
        checked={options()[key]}
        label={label}
        detail={detail}
        onChange={(on) => {
          if (key === "headless") resetConsent();
          if (fields.includes(key)) patch(key, undefined);
          setOptions({ ...options(), [key]: on });
        }}
      />
    );
  }

  return (
    <form
      class="space-y-3 text-xs"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {preset?.needs}
      {view.kind === "custom" && (
        <Field label="Name">
          <Input
            value={name()}
            onInput={(event) => {
              resetConsent();
              setName(event.currentTarget.value);
            }}
          />
        </Field>
      )}
      {(view.kind === "custom" || view.kind === "edit") && (
        <>
          {row && (
            <>
              <p>Blank keeps values.</p>
              <details>
                <summary class="cursor-pointer">Clear fields</summary>
                <For each={fields}>
                  {(field) => option(field, `Clear ${field}`)}
                </For>
              </details>
              <Show when={entry().url}>
                {option(
                  "authorization",
                  "Keep Authorization if the host changes",
                  "Sends credentials to the new host.",
                )}
              </Show>
            </>
          )}
          <ToolFields
            entry={entry()}
            patch={patch}
            original={row?.entry}
            onSwitch={() => update({})}
          />
          {adding && (
            <details>
              <summary class="cursor-pointer">JSON</summary>
              <Textarea
                class="max-h-60 font-mono"
                aria-label="Tool as JSON"
                value={JSON.stringify(entry(), null, 2)}
                onChange={(event) => onJson(event.currentTarget.value)}
              />
            </details>
          )}
          <SettingsError message={invalid()} />
        </>
      )}
      {copying && <p>Copies credentials from {row?.agents[0]}.</p>}
      {global() &&
        option("global", "Confirm global changes", "Affects other projects.")}
      {shared() &&
        option(
          "shared",
          "Save to a shared file",
          "Others may read credentials.",
        )}
      {(adding || copying) && (
        <fieldset class="min-w-0">
          <legend>Agents that get it</legend>
          <div class={CARD}>
            <For each={props.targets}>
              {(target) => (
                <CheckRow
                  checked={ticked(target)}
                  disabled={!!reason(target)}
                  onChange={(on) => {
                    resetConsent();
                    setTicks({ ...ticks(), [target.id]: on });
                  }}
                  icon={<AgentGlyph agent={target.icon} size={14} />}
                  label={target.label}
                  detail={`${fileLabel(target.file)} ${reason(target)}`}
                />
              )}
            </For>
          </div>
        </fieldset>
      )}
      {preset?.window &&
        props.headless &&
        option("headless", "Work without a window")}
      <For each={plan()}>{(line) => <p class="break-words">{line}</p>}</For>
      <Show when={!invalid() && selected().length}>
        <code class="whitespace-pre-wrap break-words">
          {[...new Set(selected().map((t) => preview(values(t))))].join("\n")}
        </code>
        <p class="whitespace-pre-line">{steps()}</p>
      </Show>
      <SettingsError message={error()} />
      <Show when={error()}>
        <p class="whitespace-pre-line">
          {props.results?.map(resultText).join("\n")}
        </p>
        <Button
          type="button"
          variant="outline"
          disabled={!props.targets.some((t) => t.file?.revision)}
          onClick={() => {
            resetConsent();
            setError("");
          }}
        >
          Review updated files
        </Button>
      </Show>
      <div class={DIALOG_ACTIONS}>
        <Button
          type="button"
          variant="outline"
          onClick={() => props.onView(adding ? { kind: "pick" } : undefined)}
        >
          {adding ? "Back" : "Cancel"}
        </Button>
        <Button
          type="submit"
          variant={view.kind === "remove" ? "destructive" : "default"}
          disabled={!ready()}
        >
          {saving() ? "Saving…" : action}
        </Button>
      </div>
    </form>
  );
}
