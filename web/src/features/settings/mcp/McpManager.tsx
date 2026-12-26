import {
  agentSettings,
  connectAgentSettings,
  resolveAgentProfiles,
} from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { CARD, SettingGroup, SettingsError } from "../SettingsForm";

import {
  type ToolChange,
  type SaveResult,
  type Undo,
  type ToolConfig,
  PRESETS,
  fileLabel,
  toolRows,
  toolTargets,
} from "./tools";
import { EMPTY, summary } from "./mcpTools";
import type { View } from "./mcpTools";
import { ToolComparison, ToolActions } from "./ToolComparison";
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
    setError("");
    try {
      const next = await invoke<ToolConfig>("mcp_config_read", { spaceId });
      if (next.v !== 2) throw new Error("Unsupported format");
      if (current !== generation) return false;
      if (view()?.kind === "apply" || view()?.kind === "agents")
        setView(undefined);
      setConfig(next);
      return true;
    } catch {
      if (current === generation) {
        setConfig(EMPTY);
        setError("Could not reload MCP files. Retry.");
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
      setSteps([]);
      setResults([]);

      setView(undefined);
      void load(spaceId);
      void status.refresh(spaceId);
    },
  );

  const rows = createMemo(() => toolRows(config().files));
  const targets = createMemo(() =>
    toolTargets(
      config().files,
      resolveAgentProfiles(agentSettings()),
      config().unsupported,
    ),
  );
  const target = (id: string) => targets().find((t) => t.id === id);
  const problems = () =>
    config()
      .files.flatMap((file) => file.error || [])
      .join("\n");
  const retry = () => !loading() && (problems() || !config().files.length);

  /** Resolves to what went wrong, or nothing. */
  async function save(
    changes:
      | ToolChange[]
      | { v: 2; agent: string; undo: Undo; allowGlobal?: boolean },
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
        if (!loaded) return "Could not reload MCP files. Use Retry to reload.";
        return "Some files failed. Review before retrying.";
      }
      setConfig(saved);
      setError("");
      setSteps(next);
      setView(undefined);
    } catch (e) {
      if (current !== generation) return;
      if (!(await load(spaceId))) return "Could not reload MCP files. Retry.";
      return /stale revision/i.test(String(e))
        ? "A file changed on disk meanwhile. Try again."
        : "Could not save MCP files.";
    }
  }

  async function restore(result: SaveResult) {
    if (!result.undo || undoing()) return;
    const global = target(result.agent)?.file?.scope === "global";
    if (
      global &&
      !window.confirm(`Undo global changes to ${result.file} across projects?`)
    )
      return;
    setUndoing(true);

    const problem = await save(
      {
        v: 2,
        agent: result.agent,
        undo: result.undo,
        ...(global ? { allowGlobal: true } : {}),
      },
      [],
    );
    if (problem) setError(problem);
    setUndoing(false);
  }

  return (
    <SettingGroup
      title="Extra tools for agents"
      note="Tools like library documentation. Tyller’s connection needs nothing here."
      plain
      action={
        <div class="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={loading() || status.checking()}
            onClick={() => {
              if (retry()) void load(props.spaceId);
              void status.refresh(props.spaceId);
            }}
          >
            {retry() ? "Retry" : "Refresh checks"}
          </Button>
          <Button
            type="button"
            variant="outline"
            disabled={loading() || !config().files.length}
            onClick={() => setView({ kind: "pick" })}
          >
            Add tool
          </Button>
        </div>
      }
    >
      <Show when={config().home}>
        This is your home folder. Codex settings affect all projects.
      </Show>
      <ul class={CARD} aria-label="Extra tools">
        <For
          each={rows()}
          fallback={
            <li class="px-3 py-2.5 text-[11px] text-muted-foreground">
              {loading() ? "Loading…" : "No tools yet. Choose Add tool."}
            </li>
          }
        >
          {(row) => (
            <li class="flex min-h-11 flex-wrap items-center gap-2 px-3 py-2">
              <div class="flex min-w-0 flex-1 flex-col gap-0.5">
                <span class="break-words text-xs font-medium">{row.name}</span>
                <ToolStatus warning={status.warning(row)} />
                <Show
                  when={row.variants.length === 1}
                  fallback="Settings differ across agents"
                >
                  <details class="text-[11px] text-muted-foreground">
                    <summary
                      aria-label={`Details for ${row.name}`}
                      class="cursor-pointer truncate font-mono focus-visible:ring-2 pointer-coarse:py-2"
                    >
                      {summary(row.entry)}
                    </summary>
                    <code class="break-words">{summary(row.entry)}</code>
                  </details>
                </Show>
              </div>
              <span class="flex flex-wrap gap-1.5 max-sm:order-last max-sm:w-full">
                <For each={row.agents}>
                  {(id) => (
                    <span
                      role="img"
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
              <Show
                when={row.variants.length > 1}
                fallback={
                  <ToolActions row={row} label={row.name} onView={setView} />
                }
              >
                <Button
                  type="button"
                  variant="outline"
                  aria-label={`Compare ${row.name}`}
                  onClick={() => setView({ kind: "compare", group: row })}
                >
                  Compare
                </Button>
              </Show>
            </li>
          )}
        </For>
      </ul>
      <For each={results()}>
        {(result) => (
          <div class="flex items-center justify-between text-xs">
            <span>
              {fileLabel(target(result.agent)?.file)} · {result.status}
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
        <div role="status" class="text-xs whitespace-pre-line">
          <p>Saved. Next:</p>
          {steps().join("\n")}
        </div>
      </Show>
      <SettingsError message={error() || problems()} />
      <Show when={view()}>
        {(shown) => (
          <Dialog
            title={title(shown())}
            titleClass="capitalize"
            onDismiss={() => setView(undefined)}
          >
            <Show when={shown()} keyed>
              {(now) =>
                now.kind === "pick" ? (
                  <PresetList onView={setView} />
                ) : now.kind === "compare" ? (
                  <ToolComparison
                    group={now.group}
                    targets={targets()}
                    onView={setView}
                  />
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

function title(view: View) {
  if (view.kind === "pick") return "Add tool";
  if (view.kind === "custom") return "Custom tool";
  if (view.kind === "preset") return view.preset.label;
  if (view.kind === "compare") return `Compare ${view.group.name}`;
  return `${view.kind} ${view.row.name}`;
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
      {choice("Custom", "MCP server.", "Enter a command or URL.", {
        kind: "custom",
      })}
    </ul>
  );
}
