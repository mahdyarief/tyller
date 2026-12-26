import { checkAgentCommand } from "@/features/agents";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { DIALOG_ACTIONS, Field, SettingsError } from "../SettingsForm";
import {
  changedFields,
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
import { NAME, pretty, draftError } from "./mcpTools";
import type { View } from "./mcpTools";
import { AgentList, CheckRow, WritePreview, ToolFields } from "./McpToolLists";

export function ToolForm(props: {
  view: Exclude<View, { kind: "pick" | "compare" }>;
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
  const [consent, setConsent] = createSignal<Record<string, boolean>>({});
  const [jsonError, setJsonError] = createSignal("");
  const [noWindow, setNoWindow] = createSignal(true);
  const [found, setFound] = createSignal<string[]>([]);
  // What the person changed; the rest follows from what is on the computer.
  const [ticks, setTicks] = createSignal<Record<string, boolean>>({});

  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);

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
    const unavailable = incompatibility(target, {});
    if (unavailable) return unavailable;
    if (has(target.id))
      return view.kind === "apply" ? "Already uses this version" : "";
    if (Object.hasOwn(target.file?.servers ?? {}, name().trim()))
      return row ? `Has another ${name()} · edit separately` : "Already has it";
    return incompatibility(target, row?.entry ?? entryFor(target.id));
  };
  const ticked = (target: ToolTarget) =>
    !reason(target) &&
    (ticks()[target.id] ??
      (row
        ? view.kind !== "apply" && has(target.id)
        : found().includes(target.id)));

  const changes = createMemo((): ToolChange[] => {
    const key = name().trim();
    return props.targets.flatMap((target): ToolChange[] => {
      if (reason(target)) return [];
      const base: ToolChange = {
        v: 2,
        agent: target.id,
        revision: target.file?.revision,
      };
      if (target.file?.scope === "global" && consent().global)
        base.allowGlobal = true;
      if (target.file?.shared && consent().shared) base.allowShared = true;
      if (has(target.id) && !target.file?.servers?.[key]) return [];
      if (view.kind === "remove" || (view.kind === "agents" && !ticked(target)))
        return has(target.id) ? [{ ...base, remove: [key] }] : [];
      if (view.kind === "edit") {
        if (!has(target.id)) return [];
        const fields = replaceFields(entry());
        for (const field of cleared()) fields[field] = { op: "clear" };
        if (!Object.keys(fields).length) return [];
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
      if (!ticked(target) || has(target.id)) return [];
      if (!row)
        return [
          {
            ...base,
            set: { [key]: { fields: replaceFields(entryFor(target.id)) } },
          },
        ];
      const source = props.targets.find((t) => t.id === row.agents[0])?.file;
      if (!source?.revision || source.servers?.[key] !== row.entry) return [];
      return [
        {
          ...base,
          set: {
            [key]: {
              source: {
                agent: source.agent,
                revision: source.revision,
                name: key,
              },
            },
          },
        },
      ];
    });
  });
  const plan = () => {
    const set = changes().filter((change) => change.set);
    const remove = changes().filter((change) => change.remove);
    const files = (list: ToolChange[]) =>
      list
        .map(
          ({ agent }) => props.targets.find((t) => t.id === agent)?.file?.file,
        )
        .join(", ");
    const action =
      view.kind === "edit"
        ? `Changes ${[...changedFields(entry()), ...cleared()].join(", ")} in`
        : `Adds ${name().trim()} to`;
    return [
      set.length && `${action} ${files(set)}.`,
      remove.length && `Removes ${name()} from ${files(remove)}.`,
    ].filter(Boolean);
  };
  const nameError = () =>
    name().trim() && !NAME.test(name().trim())
      ? "Use letters, digits, - and _."
      : "";
  const written = () =>
    props.targets.filter((target) =>
      changes().some((change) => change.agent === target.id),
    );
  const shared = () => written().some((target) => target.file?.shared);
  const global = () =>
    written().some((target) => target.file?.scope === "global");
  const invalid = () => nameError() || jsonError() || draftError(entry());
  const ready = () =>
    !saving() &&
    !error() &&
    (!shared() || consent().shared) &&
    (!global() || consent().global) &&
    !invalid() &&
    changes().length > 0 &&
    !!name().trim() &&
    (view.kind !== "custom" || !!entry().command || !!entry().url);

  function resetConsent() {
    setConsent({});
  }

  const sets = () => written().filter((_, index) => changes()[index].set);
  const steps = () =>
    sets().map((target) =>
      nextStep(name().trim(), row?.entry ?? entryFor(target.id), target),
    );

  async function submit() {
    if (!ready()) return;
    setSaving(true);
    setError("");
    const problem = await props.onSave(changes(), steps());

    setError(problem ?? "");
    setSaving(false);
  }

  function patch(key: string, value: unknown) {
    resetConsent();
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
    resetConsent();
    setEntry(parsed.entry);
    setCleared([]);
    if (parsed.name) setName(parsed.name);
  }

  return (
    <form
      class="flex min-w-0 flex-col gap-3 text-xs"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {preset?.needs}
      <Show when={view.kind === "custom"}>
        <Field label="Name">
          <Input
            value={name()}
            aria-invalid={nameError() ? "true" : undefined}
            onInput={(event) => {
              resetConsent();
              setName(event.currentTarget.value);
            }}
          />
        </Field>
      </Show>
      <Show when={view.kind === "custom" || view.kind === "edit"}>
        <Show when={row}>
          <p>Leave blank to keep.</p>
          <details>
            <summary class="cursor-pointer">Clear existing fields</summary>
            <For each={present(row?.entry ?? {})}>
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
          </details>
          <Show when={entry().url && row?.entry.transport === "http"}>
            <CheckRow
              checked={keepAuthorization()}
              onChange={setKeepAuthorization}
              label="Keep Authorization if the host changes"
              detail="Sends credentials to the new host."
            />
          </Show>
        </Show>
        <ToolFields
          entry={entry()}
          patch={patch}
          original={row?.entry}
          onSwitch={() => {
            resetConsent();
            setEntry({});
            setJsonError("");
          }}
        />
        <Show when={adding}>
          <details>
            <summary class="cursor-pointer">JSON</summary>
            <Textarea
              class="mt-1 max-h-60 font-mono"
              aria-label="Tool as JSON"
              value={pretty(entry())}
              onChange={(event) => onJson(event.currentTarget.value)}
            />
          </details>
        </Show>
        <SettingsError message={invalid()} />
      </Show>
      <Show when={view.kind === "agents" || view.kind === "apply"}>
        <p>Copies credentials from {row?.agents[0]} on this computer.</p>
      </Show>
      <For each={["global", "shared"]}>
        {(scope) => (
          <Show when={scope === "global" ? global() : shared()}>
            <CheckRow
              checked={consent()[scope]}
              onChange={(on) => setConsent({ ...consent(), [scope]: on })}
              label={
                scope === "global"
                  ? "Confirm global changes"
                  : "Save to a shared file"
              }
              detail={
                scope === "global"
                  ? "Affects other projects."
                  : "Other users may read credentials."
              }
            />
          </Show>
        )}
      </For>
      <Show when={adding || view.kind === "agents" || view.kind === "apply"}>
        <AgentList
          targets={props.targets}
          reason={reason}
          ticked={ticked}
          onTick={(id, on) => {
            resetConsent();
            setTicks((now) => ({ ...now, [id]: on }));
          }}
        />
      </Show>
      <Show when={preset?.window && props.headless}>
        <CheckRow
          checked={noWindow()}
          onChange={(on) => {
            resetConsent();
            setNoWindow(on);
          }}
          label="Work without a window"
        />
      </Show>
      <div class="break-words">
        <For each={plan()}>{(line) => <p>{line}</p>}</For>
      </div>
      <WritePreview
        targets={invalid() ? [] : sets()}
        entryFor={(id) => row?.entry ?? entryFor(id)}
        steps={steps()}
      />
      <SettingsError message={error()} />
      <Show when={error()}>
        <p class="whitespace-pre-line">
          {props.results.map((r) => `${r.file} · ${r.status}`).join("\n")}
        </p>
        <Button
          type="button"
          variant="outline"
          disabled={!props.targets.some((t) => t.file?.revision)}
          onClick={() => {
            resetConsent();
            setKeepAuthorization(false);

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
          {saving()
            ? "Saving…"
            : view.kind === "apply"
              ? "Apply"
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
