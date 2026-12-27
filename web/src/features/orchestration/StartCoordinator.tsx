import { agentSettings, enabledAgentProfiles } from "@/features/agents";
import { Button } from "@/ui/button";
import { Select } from "@/ui/select";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { errorText } from "./approveGroup";
import AgentSelect, { TrustHint } from "./AgentSelect";
import type { DetectedAgent } from "./WorkerPanel";

export function agentCommandFor(
  agent:
    | {
        id: string;
        command?: string;
        workspaceCommands?: Record<string, string>;
      }
    | undefined,
) {
  if (!agent) return "";
  return (
    (agent.workspaceCommands as Record<string, string> | undefined)?.local ??
    agent.command ??
    agent.id
  );
}

/** Drops only the folder of the program: every option stays readable. */
export const shortCommand = (command: string) =>
  command.replace(/^[^\s='"]*[\\/](?=[^\s\\/])/, "…/");

const APPROVALS = [
  { value: "ask", label: "Ask permission" },
  { value: "always", label: "Always allow" },
] as const;

export function ApprovalMode(props: {
  approval?: string;
  canSetApproval?: boolean;
  onChange: (mode: "ask" | "always") => Promise<void>;
}): JSX.Element {
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [optimistic, setOptimistic] = createSignal<"ask" | "always">();
  const value = () =>
    optimistic() ?? (props.approval === "always" ? "always" : "ask");
  createEffect(
    () => props.approval,
    () => {
      setOptimistic(undefined);
    },
  );
  const readOnly = () => props.canSetApproval !== true;
  function change(next: "ask" | "always") {
    if (pending() || readOnly() || next === value()) return;
    const previous = value();
    setError("");
    setOptimistic(next);
    setPending(true);
    void (async () => {
      try {
        await props.onChange(next);
      } catch (e) {
        setOptimistic(previous);
        setError(errorText(e));
      } finally {
        setPending(false);
      }
    })();
  }
  return (
    <Show when={props.approval !== undefined}>
      <div class="flex min-w-0 flex-col gap-1">
        <div class="flex min-w-0 items-center gap-2">
          <span class="min-w-0 flex-1">Worker approval</span>
          <Select
            label="Worker approval"
            class="min-w-0 max-w-full"
            value={value()}
            options={APPROVALS}
            disabled={readOnly() || pending()}
            onChange={change}
          />
        </div>
        <Show when={value() === "always"}>
          <p class="break-words text-koma-dim">
            Workers start without asking, at most 4 at once, at your cost.
          </p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="select-text break-words text-destructive">
            {error()}
          </p>
        </Show>
      </div>
    </Show>
  );
}

export type StartCoordinatorProps = {
  agents?: DetectedAgent[];
  canStart?: boolean;
  canManage?: boolean;
  lastProvider?: string;
  added?: Record<string, string>;
  trustAsked?: string[];
  busy?: boolean;
  start: (provider: string, command: string) => void | Promise<void>;
  adopt: (tabId: number, pane: number) => void | Promise<void>;
  /** Folds the coordinator settings out and in. */
  settingsOpen?: boolean;
  onSettings?: () => void;
};

export default function StartCoordinator(props: StartCoordinatorProps) {
  const allowed = () => props.canStart ?? props.canManage ?? false;
  const profiles = createMemo(() => enabledAgentProfiles(agentSettings()));
  const [picked, setPicked] = createSignal<string>();
  const [starting, setStarting] = createSignal(false);
  const [adopting, setAdopting] = createSignal<number>();
  const [error, setError] = createSignal("");
  const selectedId = () => {
    const list = profiles();
    const pick = picked();
    if (pick && list.some((a) => a.id === pick)) return pick;
    const last = props.lastProvider;
    if (last && list.some((a) => a.id === last)) return last;
    return list[0]?.id ?? "";
  };
  const selected = () => profiles().find((agent) => agent.id === selectedId());
  const command = () => agentCommandFor(selected());
  const label = () => selected()?.label ?? selectedId();
  const frozen = () => props.busy || starting() || adopting() !== undefined;
  async function onStart() {
    if (frozen() || !selectedId()) return;
    setError("");
    setStarting(true);
    try {
      await props.start(selectedId(), command());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setStarting(false);
    }
  }
  async function onAdopt(tabId: number, pane: number) {
    if (frozen()) return;
    setError("");
    setAdopting(tabId);
    try {
      await props.adopt(tabId, pane);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setAdopting(undefined);
    }
  }
  return (
    <section
      aria-label="Advanced terminal coordinator"
      class="flex min-w-0 flex-col gap-2"
    >
      <p class="break-words text-koma-dim">
        Advanced: run a separate coordinator in a terminal. You can chat without starting it.
      </p>
      <Show
        when={allowed()}
        fallback={
          <p class="break-words text-koma-dim">
            You need permission to manage this Space to start a terminal coordinator.
          </p>
        }
      >
        <div class="flex min-w-0 flex-wrap items-center gap-2">
          <AgentSelect
            label="Coordinator agent"
            value={selectedId()}
            disabled={frozen()}
            onChange={(id) => setPicked(id)}
          />
          <Button
            size="sm"
            disabled={frozen() || !selectedId()}
            onClick={() => void onStart()}
          >
            Start terminal coordinator
          </Button>
          <Show when={props.onSettings}>
            <Button
              size="sm"
              variant="ghost"
              aria-expanded={props.settingsOpen ? "true" : "false"}
              onClick={() => props.onSettings?.()}
            >
              Coordinator settings
            </Button>
          </Show>
        </div>
        <p class="break-words text-koma-dim">
          Turns on workers for this Space, opens {label()} in a new tab and
          tells it how to use them.
          {/* Without the host's answer the added options are not known. */}
          <Show when={props.added}>
            {(added) => {
              const full = () =>
                [command(), added()[selectedId()]].filter(Boolean).join(" ");
              return (
                <>
                  {" "}
                  Runs:{" "}
                  <code class="break-words" title={full()}>
                    {shortCommand(full())}
                  </code>
                </>
              );
            }}
          </Show>
        </p>
        <TrustHint agents={[selectedId()]} asked={props.trustAsked} />
      </Show>
      <Show when={allowed() && (props.agents ?? []).length > 0}>
        <div class="border-b border-koma-border pb-1 text-[11px] font-semibold text-koma-dim">
          OR USE AN AGENT THAT IS OPEN
        </div>
        <For each={props.agents ?? []}>
          {(agent) => {
            const full = `${agent.title ? `${agent.title} · ` : ""}${agent.name}${
              agent.status ? ` ${agent.status}` : ""
            }`;
            return (
              <div class="flex min-w-0 flex-wrap items-center gap-2">
                <span class="min-w-0 flex-1 truncate" title={full}>
                  {full}
                </span>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={frozen()}
                  onClick={() => void onAdopt(agent.tabId, agent.pane)}
                >
                  Let it use workers
                </Button>
              </div>
            );
          }}
        </For>
        <p class="break-words text-koma-dim">
          No restart. The text is pasted into its terminal; you press Enter.
        </p>
      </Show>
      <Show when={error()}>
        <p role="alert" class="select-text break-words text-destructive">
          {error()}
        </p>
      </Show>
    </section>
  );
}
