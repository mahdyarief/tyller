import { commands } from "@/core/commands";
import { displayAgent } from "@/features/agents";
import { AgentMark } from "@/features/header/AgentMark";
import { Icon } from "@/ui/icon";
import { Switch } from "@/ui/switch";
import {
  ArrowDown01Icon,
  ArrowUp01Icon,
  Loading03Icon,
  Notification03Icon,
} from "@hugeicons/core-free-icons";
import { createSignal, For, onSettled, Show } from "solid-js";

const agents = [
  "claude",
  "codex",
  "gemini",
  "antigravity",
  "pi",
  "opencode",
  "openclaude",
  "commandcode",
  "kilo",
] as const;

export function AgentAlerts(props: {
  /** Unknown until the host has sent the bell. */
  muted?: readonly string[];
  pending: boolean;
  workOff?: boolean;
  onMuteWork: (muted: boolean) => void;
  onMute: (agent: string, muted: boolean) => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [enabled, setEnabled] = createSignal<ReadonlySet<string>>(new Set());
  const [installing, setInstalling] = createSignal<string>();
  const [error, setError] = createSignal("");

  const isMuted = (agent: string) => !!props.muted?.includes(agent);
  const on = () => [...enabled()].filter((agent) => !isMuted(agent)).length;

  const markEnabled = (agent: string) =>
    setEnabled((current) => new Set([...current, agent]));
  onSettled(() => {
    let active = true;
    for (const agent of agents) {
      void commands
        .agentHooksStatus(agent)
        .then((ready) => {
          if (active && ready) markEnabled(agent);
        })
        .catch(console.error);
    }
    return () => {
      active = false;
    };
  });

  const enable = async (agent: string) => {
    setInstalling(agent);
    setError("");
    try {
      await commands.agentEnableHooks(agent);
      markEnabled(agent);
    } catch (error) {
      setError(String(error));
    } finally {
      setInstalling(undefined);
    }
  };

  return (
    <div class="border-t border-border/60 p-1">
      <button
        type="button"
        aria-expanded={open() ? "true" : "false"}
        onClick={() => setOpen((previous) => !previous)}
        class="flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-[10px] font-medium uppercase tracking-wide text-muted-foreground/70 transition-colors hover:text-foreground"
      >
        <Icon icon={Notification03Icon} size={11} strokeWidth={2} />
        Agent alerts
        <span class="ml-auto flex items-center gap-1.5 normal-case tracking-normal">
          <Show when={on()}>
            <span class="text-[10px] text-muted-foreground/60">
              {on()} on
            </span>
          </Show>
          <Icon
            icon={open() ? ArrowUp01Icon : ArrowDown01Icon}
            size={13}
            strokeWidth={2}
          />
        </span>
      </button>
      <Show when={open()}>
        <div class="flex min-h-7 items-center gap-2 px-2 py-1 text-[12px] text-muted-foreground pointer-coarse:min-h-10">
          <span class="flex-1">Coordinator and tasks</span>
          <Switch
            size="sm"
            aria-label="Coordinator and task updates"
            checked={!props.workOff}
            disabled={!props.muted || props.pending}
            onCheckedChange={(checked) => props.onMuteWork(!checked)}
          />
        </div>
        <For each={agents}>
          {(agent) => (
            <div class="flex min-h-7 items-center gap-2 px-2 py-1 pointer-coarse:min-h-10">
              <AgentMark agent={agent} size={14} />
              <span class="flex-1 truncate text-[12px] text-muted-foreground">
                {displayAgent(agent)}
              </span>
              <Show
                when={enabled().has(agent)}
                fallback={
                  <button
                    type="button"
                    onClick={() => void enable(agent)}
                    disabled={installing() !== undefined}
                    aria-label={`Enable ${displayAgent(agent)} alerts`}
                    class="flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-60"
                  >
                    <Show when={installing() === agent}>
                      <Icon
                        icon={Loading03Icon}
                        size={12}
                        strokeWidth={1.75}
                        class="animate-spin"
                      />
                    </Show>
                    {installing() === agent ? "Enabling" : "Enable"}
                  </button>
                }
              >
                <span class="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                  {isMuted(agent) ? "Muted" : "On"}
                  <Switch
                    size="sm"
                    aria-label={`${displayAgent(agent)} alerts`}
                    checked={!isMuted(agent)}
                    disabled={!props.muted || props.pending}
                    onCheckedChange={(checked) => props.onMute(agent, !checked)}
                  />
                </span>
              </Show>
            </div>
          )}
        </For>
        <Show when={error()}>
          <p role="alert" class="px-2 py-1 text-xs text-destructive">
            {error()}
          </p>
        </Show>
      </Show>
    </div>
  );
}
