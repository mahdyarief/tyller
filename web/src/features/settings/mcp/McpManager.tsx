import {
  agentSettings,
  connectAgentSettings,
  resolveAgentProfiles,
} from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import {
  Add01Icon,
  Delete02Icon,
  Edit02Icon,
  UserMultiple02Icon,
} from "@hugeicons/core-free-icons";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { CARD, SettingGroup, SettingsError } from "../SettingsForm";
import { RowActions } from "../RowActions";
import {
  type ToolChange,
  type SaveResult,
  type Undo,
  type ToolConfig,
  PRESETS,
  toolRows,
  toolTargets,
} from "./tools";
import { EMPTY, summary } from "./mcpTools";
import type { View } from "./mcpTools";
import { ToolForm } from "./McpToolForm";
import { createToolStatus, ToolStatus } from "./ToolStatus";

/** The extra tools (MCP servers) of the agents in one project. */
export function McpManager(props: { spaceId: string }) {
  connectAgentSettings();
  const [config, setConfig] = createSignal<ToolConfig>(EMPTY);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal("");
  const [steps, setSteps] = createSignal<string[]>([]);
  const [results, setResults] = createSignal<SaveResult[]>([]);
  const [undoing, setUndoing] = createSignal(false);
  const [view, setView] = createSignal<View>();
  const status = createToolStatus();
  let generation = 0;

  async function load(spaceId: string) {
    const current = ++generation;
    setLoading(true);
    try {
      const next = await invoke<ToolConfig>("mcp_config_read", { spaceId });
      if (next.v !== 2) throw new Error("Unsupported format");
      if (current !== generation) return false;
      setConfig(next);
      return true;
    } catch {
      if (current === generation) {
        setConfig(EMPTY);
        setError("Could not reload MCP files. Reopen this Space to retry.");
      }
      return false;
    } finally {
      if (current === generation) setLoading(false);
    }
  }

  createEffect(
    () => props.spaceId,
    (spaceId) => {
      setConfig(EMPTY);
      setError("");
      setSteps([]);
      setResults([]);
      setView(undefined);
      void load(spaceId);
      void status.refresh(spaceId);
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
  async function save(
    changes: ToolChange[] | { v: 2; agent: string; undo: Undo },
    next: string[],
  ) {
    const current = generation;
    const spaceId = props.spaceId;
    status.clear();
    try {
      const saved = await invoke<ToolConfig>("mcp_config_save", {
        spaceId,
        changes,
      });
      if (current !== generation) return;
      if (saved.v !== 2) throw new Error("Unsupported format");
      setResults(saved.results ?? []);
      if (
        saved.reloadFailed ||
        saved.results?.some(
          (r) => r.status === "failed" || r.status === "pending",
        )
      ) {
        setSteps([]);
        const loaded = await load(spaceId);
        if (!loaded)
          return "Could not reload MCP files. Reopen this Space to retry.";
        return "Some files could not be saved. Review the updated files before retrying.";
      }
      setConfig(saved);
      setError("");
      setSteps(next);
      setView(undefined);
    } catch (e) {
      if (current !== generation) return;
      const message = String(e);
      // Part of it may be written, or the file changed: show what is there now.
      if (!(await load(spaceId)))
        return "Could not reload MCP files. Reopen this Space to retry.";
      if (!/stale revision/i.test(message))
        return "Could not save MCP files. Check the selected files and try again.";
      const kind = view()?.kind;
      if (kind === "preset" || kind === "custom")
        return "A file changed on disk meanwhile. Check the agents and try again.";
      setView(undefined);
      setError(
        "A file changed on disk meanwhile. This list is up to date now; try again.",
      );
    }
  }

  async function restore(result: SaveResult) {
    if (!result.undo || undoing()) return;
    setUndoing(true);
    const problem = await save(
      { v: 2, agent: result.agent, undo: result.undo },
      [],
    );
    if (problem) setError(problem);
    setUndoing(false);
  }

  return (
    <SettingGroup
      title="Extra tools for agents"
      note="Such as a browser or current library documentation. You choose which agents get a tool in this project. Tyller's own connection between agents needs nothing here."
      plain
      action={
        <div class="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={loading() || status.checking()}
            onClick={() => void status.refresh(props.spaceId)}
          >
            Refresh checks
          </Button>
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
        </div>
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
                <ToolStatus warning={status.warning(row)} />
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
      <For each={results()}>
        {(result) => (
          <div class="flex items-center justify-between text-xs">
            <span>
              {result.file} · {result.status}
            </span>
            <Show when={result.undo}>
              <Button
                type="button"
                variant="outline"
                disabled={undoing() || !!view()}
                onClick={() => void restore(result)}
              >
                Undo
              </Button>
            </Show>
          </div>
        )}
      </For>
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
                    results={results()}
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

export default McpManager;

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
