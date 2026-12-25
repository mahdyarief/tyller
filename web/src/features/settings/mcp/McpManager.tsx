import { errorMessage } from "@/core/errorMessage";
import {
  agentSettings,
  checkAgentCommand,
  connectAgentSettings,
  resolveAgentProfiles,
} from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/tabPresentation";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import { Textarea } from "@/ui/textarea";
import {
  Add01Icon,
  Delete02Icon,
  Edit02Icon,
  UserMultiple02Icon,
} from "@hugeicons/core-free-icons";
import { invoke } from "@tauri-apps/api/core";
import {
  createEffect,
  createMemo,
  createSignal,
  type Element,
  For,
  Show,
} from "solid-js";
import {
  CARD,
  DIALOG_ACTIONS,
  Field,
  FieldLabel,
  SettingGroup,
  SettingsError,
} from "../form";
import { RowActions } from "../RowActions";
import {
  changedFields,
  hasHidden,
  nextSteps,
  PRESETS,
  type Preset,
  parseTool,
  sharedPart,
  type ToolChange,
  type ToolConfig,
  type ToolEntry,
  type ToolRow,
  type ToolTarget,
  toolRows,
  toolTargets,
  withoutWindow,
} from "./tools";

type View =
  | { kind: "pick" }
  | { kind: "preset"; preset: Preset }
  | { kind: "custom" }
  | { kind: "edit" | "agents" | "remove"; row: ToolRow };

const EMPTY: ToolConfig = { files: [], home: false, headless: false };
const NAME = /^[A-Za-z0-9_-]{1,64}$/;

const summary = (entry: ToolEntry) =>
  typeof entry.url === "string"
    ? entry.url
    : [entry.command, ...(Array.isArray(entry.args) ? entry.args : [])].join(
        " ",
      );

const pretty = (entry: ToolEntry) => JSON.stringify(entry, null, 2);
const text = (value: unknown) => (typeof value === "string" ? value : "");
const lines = (value: string) =>
  value
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

const envText = (env: unknown) =>
  Object.entries((env ?? {}) as Record<string, unknown>)
    .map(([key, value]) => `${key}=${value}`)
    .join("\n");

function parseEnv(value: string): Record<string, string> {
  return Object.fromEntries(
    lines(value)
      .filter((line) => line.indexOf("=") > 0)
      .map((line) => {
        const at = line.indexOf("=");
        return [line.slice(0, at).trim(), line.slice(at + 1)];
      }),
  );
}

/** The extra tools (MCP servers) of the agents in one project. */
export function McpManager(props: { root: string }) {
  connectAgentSettings();
  const [config, setConfig] = createSignal<ToolConfig>(EMPTY);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal("");
  const [steps, setSteps] = createSignal<string[]>([]);
  const [view, setView] = createSignal<View>();
  let generation = 0;

  async function load(root: string) {
    const current = ++generation;
    setLoading(true);
    try {
      const next = await invoke<ToolConfig>("mcp_config_read", { root });
      if (current === generation) setConfig(next);
    } catch (e) {
      if (current === generation) setError(errorMessage(e));
    } finally {
      if (current === generation) setLoading(false);
    }
  }

  createEffect(
    () => props.root,
    (root) => {
      setConfig(EMPTY);
      setError("");
      setSteps([]);
      setView(undefined);
      void load(root);
    },
  );

  const rows = createMemo(() => toolRows(config().files));
  const targets = createMemo(() =>
    toolTargets(config().files, resolveAgentProfiles(agentSettings())),
  );
  const target = (id: string) => targets().find((t) => t.id === id);
  const problems = () =>
    config()
      .files.map((file) => file.error)
      .filter(Boolean)
      .join("\n");

  /** Resolves to what went wrong, or nothing. */
  async function save(changes: ToolChange[], next: string[]) {
    const current = generation;
    const root = props.root;
    try {
      const saved = await invoke<ToolConfig>("mcp_config_save", {
        root,
        changes,
      });
      if (current !== generation) return;
      setConfig(saved);
      setError("");
      setSteps(next);
      setView(undefined);
    } catch (e) {
      if (current !== generation) return;
      const message = errorMessage(e);
      // Part of it may be written, or the file changed: show what is there now.
      await load(root);
      if (!/stale revision/i.test(message)) return message;
      const kind = view()?.kind;
      if (kind === "preset" || kind === "custom")
        return "A file changed on disk meanwhile. Check the agents and try again.";
      setView(undefined);
      setError(
        "A file changed on disk meanwhile. This list is up to date now; try again.",
      );
    }
  }

  return (
    <SettingGroup
      title="Extra tools for agents"
      note="Such as a browser or current library documentation. You choose which agents get a tool in this project. Tyller's own connection between agents needs nothing here."
      plain
      action={
        <Button
          type="button"
          variant="outline"
          disabled={loading() || !config().files.length}
          onClick={() => {
            setError("");
            setView({ kind: "pick" });
          }}
        >
          <Icon icon={Add01Icon} size={12} strokeWidth={1.75} />
          Add tool
        </Button>
      }
    >
      <Show when={config().home}>
        <p class="text-[11px] text-muted-foreground">
          This workspace is your home folder, so a tool added here counts for
          every agent you start in it. For Codex that is its main settings file,{" "}
          <code class="font-mono">~/.codex/config.toml</code>, which counts
          everywhere.
        </p>
      </Show>
      <ul class={CARD} aria-label="Extra tools">
        <For
          each={rows()}
          fallback={
            <li class="px-3 py-2.5 text-[11px] text-muted-foreground">
              {loading() ? "Loading…" : "No tools yet."}
            </li>
          }
        >
          {(row) => (
            <li class="flex min-h-11 items-center gap-2 px-3 py-2">
              <div class="flex min-w-0 flex-1 flex-col gap-0.5">
                <span class="truncate text-xs font-medium">{row.name}</span>
                <code class="truncate font-mono text-[11px] text-muted-foreground">
                  {summary(row.entry)}
                </code>
              </div>
              <span class="flex shrink-0 items-center gap-1.5">
                <For each={row.agents}>
                  {(id) => (
                    <span
                      role="img"
                      class="inline-flex"
                      aria-label={target(id)?.label ?? id}
                      title={target(id)?.label ?? id}
                    >
                      <AgentGlyph
                        agent={target(id)?.icon ?? "agent"}
                        size={14}
                      />
                    </span>
                  )}
                </For>
              </span>
              <RowActions
                always
                label={row.name}
                actions={[
                  {
                    label: "Edit",
                    icon: Edit02Icon,
                    select: () => setView({ kind: "edit", row }),
                  },
                  {
                    label: "Agents",
                    icon: UserMultiple02Icon,
                    select: () => setView({ kind: "agents", row }),
                  },
                  {
                    label: "Remove",
                    icon: Delete02Icon,
                    destructive: true,
                    select: () => setView({ kind: "remove", row }),
                  },
                ]}
              />
            </li>
          )}
        </For>
      </ul>
      <Show when={steps().length}>
        <div role="status" class="text-[11px] text-muted-foreground">
          <p class="font-medium text-foreground">Saved. Next:</p>
          <For each={steps()}>{(step) => <p>{step}</p>}</For>
        </div>
      </Show>
      <SettingsError
        message={[error(), problems()].filter(Boolean).join("\n")}
      />
      <Show when={view()}>
        {(shown) => (
          <Dialog title={title(shown())} onDismiss={() => setView(undefined)}>
            <Show when={shown()} keyed>
              {(now) =>
                now.kind === "pick" ? (
                  <PresetList onView={setView} />
                ) : (
                  <ToolForm
                    view={now}
                    targets={targets()}
                    headless={config().headless}
                    onView={setView}
                    onSave={save}
                  />
                )
              }
            </Show>
          </Dialog>
        )}
      </Show>
    </SettingGroup>
  );
}

function title(view: View): string {
  switch (view.kind) {
    case "pick":
      return "Add tool";
    case "preset":
      return view.preset.label;
    case "custom":
      return "Custom tool";
    case "edit":
      return `Edit ${view.row.name}`;
    case "agents":
      return `Agents with ${view.row.name}`;
    case "remove":
      return `Remove ${view.row.name}?`;
  }
}

function ToolForm(props: {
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

function PresetList(props: { onView: (view: View) => void }) {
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

function CheckRow(props: {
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

function AgentList(props: {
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

export default McpManager;
