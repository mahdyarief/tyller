import type { AgentLaunchCommands, WorkspaceEnv } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import {
  ArrowLeft01Icon,
  PlayIcon,
  Refresh01Icon,
  Settings01Icon,
} from "@hugeicons/core-free-icons";
import {
  type AgentInstanceCount,
  type AgentLaunchRequest,
  agentSettings,
  builtinAgent,
  canChangeAgents,
  checkAgentCommand,
  InstallAgent,
  commandForWorkspace,
  connectAgentSettings,
  enabledAgentProfiles,
  isAgentLauncherId,
  saveAgentSettings,
  setWorkspaceCommand,
  updateAgent,
  validateAgentLaunchCommand,
} from "@/features/agents";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { AgentGlyph } from "./tabPresentation";
import { workspaceAction } from "./workspaceAction";

const counts = [1, 2, 3, 4] as const;

function scopeKey(env: WorkspaceEnv | undefined) {
  if (!env || env.kind === "local") return "local";
  return env.kind === "wsl" ? `wsl:${env.distro}` : `ssh:${env.host}`;
}

function workspaceLabel(env: WorkspaceEnv | undefined) {
  if (!env || env.kind === "local") return "this computer";
  return env.kind === "wsl" ? `WSL: ${env.distro}` : `SSH: ${env.host}`;
}

/** The agents Settings > CLI Agents turns on; see agentStore. */
export function AgentLauncher(props: {
  spaceId: string;
  cwd?: string | null;
  env?: WorkspaceEnv;
  commands?: AgentLaunchCommands;
  onBack(): void;
  onLaunched(tabId: number, request: AgentLaunchRequest, spaceId: string): void;
  /** /app/: the host opens the group and starts the agents itself. */
  onRemoteLaunch?(title: string, request: AgentLaunchRequest): void;
  onManageAgents?(): void;
  /** Start this agent as the Space's coordinator instead of a plain tab. */
  onStartWorkers?(provider: string, command: string): void | Promise<void>;
  /** /app: only with manage and approve; desktop always. */
  canStartWorkers?: boolean;
}) {
  const inputId = createUniqueId();
  connectAgentSettings();
  // /app/ changes commands only with full access; otherwise starts the host's.
  const readOnly = () => !canChangeAgents();
  const agents = createMemo(() => enabledAgentProfiles(agentSettings()));
  const [picked, setPicked] = createSignal<string | null>(null);
  const [instances, setInstances] = createSignal<AgentInstanceCount>(1);
  const [pending, setPending] = createSignal(false);
  const [startWorkers, setStartWorkers] = createSignal(false);
  const [startError, setStartError] = createSignal("");
  let launching = false;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  const agent = () =>
    agents().find((a) => a.id === picked()) ?? agents()[0] ?? null;
  const scope = () => scopeKey(props.env);
  // A command set for this workspace wins over the agent's own.
  const scoped = () => {
    const a = agent();
    return a ? a.workspaceCommands[scope()] !== undefined : false;
  };
  const storedCommand = () => {
    const a = agent();
    return a ? commandForWorkspace(a, scope()) : "";
  };
  const [draft, setDraft] = createSignal("");
  // Show the stored command whenever another agent is picked, or it changes
  // in Settings.
  createEffect(storedCommand, (command) => {
    setDraft(command);
  });
  const value = draft;
  const validation = () => validateAgentLaunchCommand(value());
  const defaultCommand = () => {
    const a = agent();
    return a ? builtinAgent(agentSettings(), a.id)?.command : undefined;
  };
  const [found, setFound] = createSignal<boolean | null>(null);
  const canInstall = () =>
    !readOnly() && (props.env ?? { kind: "local" }).kind === "local";
  createEffect(
    () => {
      const v = validation();
      return v.ok ? v.command : "";
    },
    (command) => {
      setFound(null);
      if (!command || !props.commands) return;
      const env = props.env ?? { kind: "local" as const };
      void checkAgentCommand(
        command,
        env.kind === "ssh" ? { kind: "ssh", host: env.host } : env,
      ).then((result) => {
        if (!disposed) setFound(result);
      });
    },
  );

  function persist(next: string): string | null {
    const a = agent();
    if (!a) return null;
    const result = validateAgentLaunchCommand(next);
    if (!result.ok) return null;
    if (!readOnly() && result.command !== storedCommand()) {
      const settings = agentSettings();
      saveAgentSettings(
        scoped()
          ? setWorkspaceCommand(settings, a, scope(), result.command)
          : updateAgent(settings, a.id, { command: result.command }),
      );
    }
    return result.command;
  }

  function resetCommand() {
    const a = agent();
    if (!a) return;
    // A workspace's own command goes first, back to the agent's.
    if (scoped()) {
      saveAgentSettings(setWorkspaceCommand(agentSettings(), a, scope(), null));
      return;
    }
    const fallback = defaultCommand();
    if (!fallback) return;
    setDraft(fallback);
    persist(fallback);
  }

  const localSpace = () => !props.env || props.env.kind === "local";
  const canOfferStart = () => {
    const entered = validation();
    const saved = storedCommand().trim();
    return (
      !!props.onStartWorkers &&
      props.canStartWorkers !== false &&
      localSpace() &&
      instances() === 1 &&
      entered.ok &&
      saved !== "" &&
      entered.command === saved
    );
  };
  createEffect(
    () => canOfferStart(),
    (offer) => {
      if (!offer) setStartWorkers(false);
    },
  );
  let keepButton: HTMLButtonElement | undefined;

  function keepForWorkspace() {
    const a = agent();
    const v = validation();
    if (!a || !v.ok) return;
    saveAgentSettings(
      setWorkspaceCommand(agentSettings(), a, scope(), v.command),
    );
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    const selected = agent();
    if (launching || !props.commands || !selected) return;
    const command = persist(value());
    if (!command) return;
    if (startWorkers() && canOfferStart() && props.onStartWorkers) {
      setStartError("");
      launching = true;
      setPending(true);
      try {
        await props.onStartWorkers(selected.id, command);
      } catch (e) {
        if (!disposed) setStartError(errorMessage(e));
      } finally {
        launching = false;
        if (!disposed) setPending(false);
      }
      return;
    }
    const count = instances();
    const { spaceId, cwd, onLaunched } = props;
    const title = count === 1 ? selected.label : `${selected.label} × ${count}`;
    const hooks = selected.integration;
    const request: AgentLaunchRequest = {
      agent:
        hooks ?? (isAgentLauncherId(selected.id) ? selected.id : "opencode"),
      command,
      instances: count,
      hooks: hooks !== null,
    };
    if (props.onRemoteLaunch) {
      props.onRemoteLaunch(title, request);
      return;
    }
    launching = true;
    setPending(true);
    try {
      const id = await workspaceAction({
        kind: "openTab",
        spaceId,
        activate: true,
        tab: {
          kind: "agentGroup",
          title,
          instances: count,
          cwd,
        },
      });
      if (id != null) onLaunched(id, request, spaceId);
    } finally {
      launching = false;
      if (!disposed) setPending(false);
    }
  }

  const unavailable = () => !props.commands || pending();

  return (
    <form
      class="animate-in fade-in-0 slide-in-from-right-2 duration-150"
      onSubmit={submit}
    >
      <div class="flex h-9 items-center gap-2 px-1">
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          class="text-muted-foreground"
          onClick={props.onBack}
          aria-label="Back to new tab menu"
        >
          <Icon icon={ArrowLeft01Icon} size={14} strokeWidth={1.75} />
        </Button>
        <div class="min-w-0">
          <div class="text-[13px] font-medium text-foreground">
            Launch agents
          </div>
          <div class="text-[10px] text-muted-foreground">
            One workspace, up to four panes
          </div>
        </div>
      </div>
      <Show when={agentSettings().builtins.length > 0 && agents().length === 0}>
        <div class="mt-1 border-t border-border/60 px-1 pt-3 text-xs text-muted-foreground">
          No agents are turned on. Turn one on, or add your own, in Settings.
        </div>
      </Show>
      <div class="mt-1 grid grid-cols-2 gap-1 border-t border-border/60 pt-1.5 pointer-coarse:gap-y-4 pointer-coarse:pt-2.5">
        <For each={agents()}>
          {(option) => (
            <button
              type="button"
              disabled={unavailable()}
              aria-pressed={option.id === agent()?.id ? "true" : "false"}
              title={commandForWorkspace(option, scope())}
              onClick={() => {
                persist(value());
                setPicked(option.id);
              }}
              class={[
                "hit-area relative flex h-7 min-w-0 items-center gap-2 rounded-md border px-2.5 text-left transition-colors outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25 disabled:pointer-events-none disabled:opacity-50",
                option.id === agent()?.id
                  ? "border-primary/35 bg-primary/10 text-foreground"
                  : "border-transparent bg-foreground/[0.035] text-muted-foreground hover:bg-accent hover:text-foreground",
              ]}
            >
              <AgentGlyph
                agent={option.icon}
                size={16}
                class={
                  option.id === agent()?.id
                    ? "text-primary"
                    : "text-muted-foreground"
                }
              />
              <span class="truncate text-xs font-medium">{option.label}</span>
            </button>
          )}
        </For>
      </div>

      <fieldset class="mt-3" disabled={unavailable()}>
        <legend class="mb-1.5 text-[11px] font-medium text-muted-foreground">
          Instances
        </legend>
        <div class="grid grid-cols-4 gap-1">
          <For each={counts}>
            {(count) => (
              <button
                type="button"
                aria-label={`${count} ${count === 1 ? "instance" : "instances"}`}
                aria-pressed={count === instances() ? "true" : "false"}
                onClick={() => setInstances(count)}
                class={[
                  "hit-area relative flex h-7 items-center justify-center gap-1.5 rounded-md border text-xs font-medium transition-colors outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25 disabled:pointer-events-none disabled:opacity-50",
                  instances() === count
                    ? "border-primary/35 bg-primary/10 text-foreground"
                    : "border-border/60 bg-background/30 text-muted-foreground hover:bg-accent hover:text-foreground",
                ]}
              >
                <PaneGlyph count={count} />
                {count}
              </button>
            )}
          </For>
        </div>
      </fieldset>

      <div class="mt-3">
        <div class="mb-1.5 flex items-center">
          <label
            for={inputId}
            class="text-[11px] font-medium text-muted-foreground"
          >
            Start command
          </label>
          <button
            type="button"
            onClick={resetCommand}
            disabled={
              unavailable() ||
              readOnly() ||
              (!scoped() && (!defaultCommand() || value() === defaultCommand()))
            }
            class="ml-auto flex items-center gap-1 rounded-md px-1 text-[10px] text-muted-foreground transition-colors hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
            title={
              scoped()
                ? `Use ${agent()?.command} here too`
                : defaultCommand()
                  ? `Reset to ${defaultCommand()}`
                  : undefined
            }
          >
            <Icon icon={Refresh01Icon} size={11} strokeWidth={1.75} />
            Reset
          </button>
        </div>
        <Input
          id={inputId}
          disabled={unavailable() || !agent()}
          readonly={readOnly()}
          value={value()}
          spellcheck="false"
          autocapitalize="off"
          autocorrect="off"
          aria-invalid={validation().ok ? "false" : "true"}
          onInput={(event) => setDraft(event.currentTarget.value)}
          onBlur={(event) => {
            // By keyboard; a press on the button never takes the focus.
            if (event.relatedTarget !== keepButton) persist(value());
          }}
          class="bg-input/40 font-mono"
          placeholder={defaultCommand()}
        />
        <div
          class={[
            "mt-1 min-h-4 text-[10px]",
            !validation().ok
              ? "text-destructive"
              : found() === false
                ? "text-amber-600 dark:text-amber-400"
                : "text-muted-foreground",
          ]}
        >
          <Show
            when={validation().ok}
            fallback={(() => {
              const v = validation();
              return v.ok ? "" : v.error;
            })()}
          >
            <Show
              when={found() !== false}
              fallback={
                <span class="flex items-start justify-between gap-2">
                  <span>
                    Not found on PATH ({workspaceLabel(props.env)}). An alias
                    still works.
                  </span>
                  <Show when={canInstall() ? agent() : null}>
                    {(a) => (
                      <InstallAgent
                        agent={a()}
                        command={value()}
                        onChecked={setFound}
                      />
                    )}
                  </Show>
                </span>
              }
            >
              <Show
                when={!scoped()}
                fallback={`Set for ${workspaceLabel(props.env)} only. Reset goes back to ${agent()?.command}.`}
              >
                <Show
                  when={!readOnly()}
                  fallback="This device needs full access to change commands."
                >
                  Aliases and flags are supported.{" "}
                  <button
                    type="button"
                    ref={(el) => {
                      keepButton = el;
                    }}
                    disabled={unavailable() || !agent()}
                    // Keeps the focus in the field: its blur saves for every workspace.
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={keepForWorkspace}
                    class="underline-offset-2 hover:text-foreground hover:underline"
                  >
                    Set for {workspaceLabel(props.env)} only
                  </button>
                </Show>
              </Show>
            </Show>
          </Show>
        </div>
      </div>

      <Show when={canOfferStart()}>
        <label class="mt-2 flex items-start gap-2 text-xs text-muted-foreground">
          <input
            type="checkbox"
            class="mt-0.5 shrink-0"
            checked={startWorkers()}
            disabled={unavailable()}
            onChange={(event) => setStartWorkers(event.currentTarget.checked)}
          />
          <span>Can start workers</span>
        </label>
      </Show>
      <Show when={startError()}>
        <p role="alert" class="mt-1 select-text text-xs text-destructive">
          {startError()}
        </p>
      </Show>

      <Button
        type="submit"
        size="sm"
        class="mt-1 w-full"
        disabled={unavailable() || !agent() || !validation().ok}
      >
        <Icon icon={PlayIcon} size={13} strokeWidth={2} />
        Launch {instances()} {instances() === 1 ? "agent" : "agents"}
      </Button>
      <button
        type="button"
        onClick={() => props.onManageAgents?.()}
        class="mt-1.5 pointer-coarse:mt-2.5 flex w-full items-center justify-center gap-1 rounded-md py-1 text-[10px] text-muted-foreground transition-colors hover:text-foreground"
      >
        <Icon icon={Settings01Icon} size={11} strokeWidth={1.75} />
        Manage agents…
      </button>
    </form>
  );
}

function PaneGlyph(props: { count: AgentInstanceCount }) {
  return (
    <span
      aria-hidden="true"
      class={[
        "grid size-3 gap-px rounded-[2px] border border-current/50 p-px",
        props.count > 1 ? "grid-cols-2" : "grid-cols-1",
        props.count > 2 && "grid-rows-2",
      ]}
    >
      <For each={counts.slice(0, props.count)}>
        {(cell) => (
          <span
            class={[
              "rounded-[1px] bg-current opacity-75",
              props.count === 3 && cell === 1 && "row-span-2",
            ]}
          />
        )}
      </For>
    </span>
  );
}
