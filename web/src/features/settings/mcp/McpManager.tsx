import {
  agentSettings,
  connectAgentSettings,
  resolveAgentProfiles,
} from "@/features/agents";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { AlertDialog, Dialog } from "@/ui/dialog";
import { Disclosure } from "@/ui/disclosure";
import { IconButton } from "@/ui/icon-button";
import { Refresh01Icon } from "@hugeicons/core-free-icons";
import { invoke } from "@tauri-apps/api/core";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { CARD, SettingGroup, SettingsError } from "../SettingsForm";
import { ToolForm } from "./McpToolForm";
import type { View } from "./mcpTools";
import { EMPTY, resultText, summary } from "./mcpTools";
import { ToolActions, ToolComparison } from "./ToolComparison";
import { createToolStatus, ToolStatus } from "./ToolStatus";
import {
  fileLabel,
  PRESETS,
  type SaveResult,
  type ToolChange,
  type ToolConfig,
  toolRows,
  toolTargets,
  type Undo,
} from "./tools";

/** The extra tools (MCP servers) of the agents in one project. */
export function McpManager(props: { spaceId: string }) {
  connectAgentSettings();
  const [config, setConfig] = createSignal<ToolConfig>(EMPTY);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal("");
  const [steps, setSteps] = createSignal("");

  const [undo, setUndo] = createSignal<SaveResult>();
  const [view, setView] = createSignal<View>();
  const status = createToolStatus();
  let generation = 0;

  async function load(results?: SaveResult[]) {
    setUndo(undefined);
    const current = ++generation;
    setLoading(true);
    const next = await invoke<ToolConfig>("mcp_config_read", {
      spaceId: props.spaceId,
    }).catch(() => undefined);
    if (current !== generation) return;
    setLoading(false);
    const valid = next?.v === 2;
    setConfig(valid ? { ...next, results } : EMPTY);
    setError(valid ? "" : "Could not reload MCP files. Retry.");
    return valid;
  }

  createEffect(
    () => props.spaceId,
    () => {
      setConfig(EMPTY);
      setSteps("");
      setView(undefined);
      refresh();
    },
  );

  function refresh() {
    void load();
    void status.refresh(props.spaceId);
  }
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

  /** Resolves to what went wrong, or nothing. */
  async function save(
    changes:
      | ToolChange[]
      | { v: 2; agent: string; undo: Undo; allowGlobal?: boolean },
    next: string,
  ) {
    const current = generation;
    setLoading(true);
    status.clear();
    const saved = await invoke<ToolConfig>("mcp_config_save", {
      spaceId: props.spaceId,
      changes,
    }).catch(String);
    if (current !== generation) return;
    setLoading(false);
    if (
      typeof saved !== "string" &&
      saved.v === 2 &&
      !saved.reloadFailed &&
      !saved.results?.some(
        (r) => r.status === "failed" || r.status === "pending",
      )
    ) {
      setConfig(saved);
      setError("");
      setSteps(next);
      setView(undefined);
      return;
    }
    if (typeof saved === "string" && /^This (tool|agent) /.test(saved))
      return "Incompatible options. Check CLI.";
    setSteps("");
    const reloaded = await load(
      typeof saved === "string" ? undefined : saved.results,
    );
    if (reloaded === undefined) return;
    const problem = !reloaded
      ? error()
      : typeof saved !== "string"
        ? "Some files failed. Review before retrying."
        : /stale revision/i.test(saved)
          ? "A file changed on disk meanwhile. Try again."
          : "Could not save MCP files.";
    // Source references in a copy dialog refer to the previous snapshot.
    if (view()?.kind === "agents" || view()?.kind === "apply") {
      setView(undefined);
      setError(problem);
    }
    return problem;
  }

  async function restore(result: SaveResult, confirmed = false) {
    if (!result.undo || loading()) return;
    const global = target(result.agent)?.file?.scope === "global";
    if (global && !confirmed) {
      setUndo(result);
      return;
    }
    setUndo(undefined);
    const problem = await save(
      { v: 2, agent: result.agent, undo: result.undo, allowGlobal: global },
      "",
    );
    if (problem) setError(problem);
  }

  function content(now: View) {
    if (now.kind === "pick") return <PresetList onView={setView} />;
    if (now.kind === "compare")
      return (
        <ToolComparison
          group={now.group}
          targets={targets()}
          onView={setView}
        />
      );
    return (
      <ToolForm
        view={now}
        targets={targets()}
        headless={config().headless}
        onView={setView}
        onSave={save}
        results={config().results}
      />
    );
  }

  return (
    <SettingGroup
      title="Extra tools for agents"
      note="For library documentation. Tyller needs nothing here."
      plain
      action={
        <div class="flex flex-wrap gap-2">
          <IconButton
            label={problems() || !config().files.length ? "Retry" : "Refresh checks"}
            icon={Refresh01Icon}
            disabled={loading() || status.checking()}
            onClick={refresh}
          />
          <Button
            variant="outline"
            disabled={loading() || !config().files.length}
            onClick={() => setView({ kind: "pick" })}
          >
            Add tool
          </Button>
        </div>
      }
    >
      {config().home && (
        <p class="text-[11px] text-muted-foreground">
          This is your home folder. Codex settings affect all projects.
        </p>
      )}
      <ul class={CARD} aria-label="Extra tools">
        <For
          each={rows()}
          fallback={
            <li class="p-3 text-xs">
              {loading() ? "Loading…" : "No tools yet."}
            </li>
          }
        >
          {(row) => {
            const different = row.variants.length > 1;
            const sources = targets().filter((agent) =>
              row.agents.includes(agent.id),
            );
            const showSources =
              sources.length > 1 || sources[0]?.file?.scope === "global";
            const description = summary(row.entry);
            return (
              <li class="flex min-h-11 flex-wrap items-center gap-2 p-3">
                <div class="min-w-0 flex-1 text-xs">
                  <p class="break-words">{row.name}</p>
                  <ToolStatus warning={status.warning(row)} />
                  {different ? (
                    "Settings differ across agents"
                  ) : showSources ? (
                    <Disclosure class="text-muted-foreground" summaryLabel={`Details for ${row.name}`}
                        summaryClass="break-words font-mono pointer-coarse:py-2" summary={description}>
                      <For each={sources}>
                        {(source) => (
                          <p class="break-words">
                            {source.label} · {fileLabel(source.file)}
                          </p>
                        )}
                      </For>
                    </Disclosure>
                  ) : (
                    <p class="break-words font-mono text-muted-foreground">
                      {description}
                    </p>
                  )}
                </div>
                <span class="flex flex-wrap gap-2 max-sm:order-last max-sm:w-full">
                  <For each={sources}>
                    {(agent) => {
                      const label = agent.label;
                      return (
                        <span role="img" aria-label={label} title={label}>
                          <AgentGlyph agent={agent.icon} size={14} />
                        </span>
                      );
                    }}
                  </For>
                </span>
                {different ? (
                  <Button
                    variant="outline"
                    aria-label={`Compare ${row.name}`}
                    onClick={() => setView({ kind: "compare", group: row })}
                  >
                    Compare
                  </Button>
                ) : (
                  <ToolActions row={row} label={row.name} onView={setView} />
                )}
              </li>
            );
          }}
        </For>
      </ul>
      <For each={config().results}>
        {(result) => (
          <div class="flex justify-between text-xs">
            {resultText(result)}
            {result.undo && (
              <Button
                variant="outline"
                disabled={loading() || !!view()}
                onClick={() => void restore(result)}
              >
                Undo
              </Button>
            )}
          </div>
        )}
      </For>
      {steps() && (
        <div role="status" class="text-xs whitespace-pre-line">
          <p>Saved. Next:</p>
          {steps()}
        </div>
      )}
      <SettingsError message={error() || problems()} />
      <Show when={undo()} keyed>
        {(result) => (
          <UndoDialog file={result.file} cancel={() => setUndo(undefined)}
            confirm={() => void restore(result, true)} />
        )}
      </Show>
      <Show when={view()}>
        {(shown) => (
          <Dialog
            title={title(shown())}
            titleClass="capitalize"
            onDismiss={() => setView(undefined)}
          >
            {content(shown())}
          </Dialog>
        )}
      </Show>
    </SettingGroup>
  );
}

function title(view: View) {
  if ("row" in view) return `${view.kind} ${view.row.name}`;
  if (view.kind === "preset") return view.preset.label;
  if (view.kind === "compare") return `Compare ${view.group.name}`;
  return view.kind === "pick" ? "Add tool" : "Custom tool";
}

export default McpManager;

function PresetList(props: { onView: (view: View) => void }) {
  const choices = [
    ...PRESETS,
    { label: "Custom", about: "Enter a command or URL." },
  ];
  return (
    <ul class={CARD}>
      <For each={choices}>
        {(preset) => (
          <li>
            <button
              type="button"
              class="flex w-full flex-col gap-0.5 px-3 py-2 text-left hover:bg-muted"
              onClick={() =>
                props.onView(
                  "entry" in preset
                    ? { kind: "preset", preset }
                    : { kind: "custom" },
                )
              }
            >
              <span class="text-xs">{preset.label}</span>
              <span class="block text-xs text-muted-foreground">
                {preset.about}
              </span>
            </button>
          </li>
        )}
      </For>
    </ul>
  );
}

function UndoDialog(props: { file: string; cancel: () => void; confirm: () => void }) {
  return (
    <AlertDialog
      title="Undo global changes?"
      description={<span class="[overflow-wrap:anywhere]">Restore the previous tool configuration in <strong>{props.file}</strong>. This affects all projects that use this file.</span>}
      onDismiss={props.cancel}
    >
      <div class="flex justify-end gap-2">
        <Button variant="outline" data-dialog-initial-focus onClick={props.cancel}>Cancel</Button>
        <Button variant="destructive" onClick={props.confirm}>Undo changes</Button>
      </div>
    </AlertDialog>
  );
}
