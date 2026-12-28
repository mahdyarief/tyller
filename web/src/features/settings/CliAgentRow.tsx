import { AGENT_INTEGRATIONS, type AgentProfile, agentSettings, builtinAgent, checkAgentCommand } from "@/features/agents";
import { AgentRelease, InstallAgent } from "@/features/agents/AgentRelease";
import { AgentGlyph } from "@/features/tabs/TabPresentation";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { Switch } from "@/ui/switch";
import { ArrowDown01Icon, ArrowUp01Icon, Delete02Icon, Edit02Icon, Refresh01Icon } from "@hugeicons/core-free-icons";
import { createSignal, onSettled, Show } from "solid-js";
import { workspaceName } from "./cliAgentOptions";
import { launchPreview } from "./PermissionFields";
import { RowActions } from "./RowActions";
import { OnOff } from "./SettingsForm";

export function IconButton(props: {
  label: string;
  icon: typeof Edit02Icon;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
}) {
  return (
    <Button
      type="button"
      size="icon"
      variant={props.danger ? "destructive" : "ghost"}
      class={props.danger ? undefined : "text-muted-foreground"}
      onClick={props.onClick}
      disabled={props.disabled}
      title={props.label}
      aria-label={props.label}
    >
      <Icon icon={props.icon} size={14} strokeWidth={1.75} />
    </Button>
  );
}

export function AgentRow(props: {
  agent: AgentProfile;
  readOnly: boolean;
  first: boolean;
  last: boolean;
  changed: boolean;
  onToggle: (enabled: boolean) => void;
  onMove: (by: -1 | 1) => void;
  onEdit: () => void;
  onReset: () => void;
  onDelete: () => void;
}) {
  const integration = () =>
    AGENT_INTEGRATIONS.find((i) => i.id === props.agent.integration);
  const [found, setFound] = createSignal<boolean | null>(null);
  onSettled(() => {
    if (!props.agent.enabled) return;
    void checkAgentCommand(props.agent.command, { kind: "local" }).then(
      setFound,
    );
  });
  const preview = launchPreview(() => props.agent, true);
  const workspaces = () => Object.keys(props.agent.workspaceCommands);
  const resetLabel = () =>
    `Reset to ${builtinAgent(agentSettings(), props.agent.id)?.command ?? "default"}`;
  return (
    <li class="flex min-h-11 items-center gap-2 px-3 py-2">
      <div
        class={[
          "flex size-7 shrink-0 items-center justify-center rounded-md bg-muted/40",
          !props.agent.enabled && "opacity-60",
        ]}
      >
        <AgentGlyph agent={props.agent.icon} size={14} />
      </div>
      <div
        class={[
          "flex min-w-0 flex-1 flex-col gap-0.5",
          !props.agent.enabled && "opacity-60",
        ]}
      >
        <span class="flex items-center gap-1.5 text-xs font-medium max-md:gap-1">
          <span class="truncate">{props.agent.label}</span>
          <Show when={props.agent.builtin}>
            <span class="shrink-0 rounded border border-border/60 px-1 text-[10px] whitespace-nowrap text-muted-foreground max-sm:hidden">
              Built-in
            </span>
          </Show>
          <Show when={integration()}>
            {(i) => (
              <span
                class="shrink-0 rounded border border-border/60 px-1 text-[10px] whitespace-nowrap text-muted-foreground"
                title={`${i().label} hooks: notifications and tab state`}
              >
                Hooks on
              </span>
            )}
          </Show>
        </span>
        <span class="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[11px] text-muted-foreground">
          <code class="truncate font-mono">{props.agent.command}{props.agent.arguments && ` ${props.agent.arguments}`}</code>
          <Show when={preview.result()?.[2]}>Set by your arguments</Show>
          <Show when={found() && props.agent.builtin && props.agent.enabled}>
            <AgentRelease agent={props.agent} readOnly={props.readOnly} onChecked={setFound} />
          </Show>
          <Show when={found() === false}>
            <span
              class="shrink-0 text-amber-600 dark:text-amber-400"
              title="Not on PATH on this computer. An alias, or a command used only in WSL or over SSH, still works."
            >
              not found
            </span>
          </Show>
          <Show when={found() === false && !props.readOnly}>
            <InstallAgent
              agent={props.agent}
              command={props.agent.command}
              onChecked={setFound}
            />
          </Show>
          <Show when={workspaces().length > 0}>
            <span
              class="shrink-0"
              title={workspaces().map(workspaceName).join(", ")}
            >
              +{workspaces().length}{" "}
              {workspaces().length === 1 ? "workspace" : "workspaces"}
            </span>
          </Show>
        </span>
      </div>
      <Show
        when={!props.readOnly}
        fallback={<OnOff on={props.agent.enabled} />}
      >
        <RowActions
          label={props.agent.label}
          actions={[
            {
              label: "Move up",
              icon: ArrowUp01Icon,
              disabled: props.first,
              select: () => props.onMove(-1),
            },
            {
              label: "Move down",
              icon: ArrowDown01Icon,
              disabled: props.last,
              select: () => props.onMove(1),
            },
            { label: "Edit", icon: Edit02Icon, select: props.onEdit },
            props.agent.builtin
              ? {
                  label: resetLabel(),
                  icon: Refresh01Icon,
                  disabled: !props.changed,
                  select: props.onReset,
                }
              : {
                  label: "Delete",
                  icon: Delete02Icon,
                  destructive: true,
                  select: props.onDelete,
                },
          ]}
        >
          <IconButton
            label="Move up"
            icon={ArrowUp01Icon}
            onClick={() => props.onMove(-1)}
            disabled={props.first}
          />
          <IconButton
            label="Move down"
            icon={ArrowDown01Icon}
            onClick={() => props.onMove(1)}
            disabled={props.last}
          />
          <IconButton label="Edit" icon={Edit02Icon} onClick={props.onEdit} />
          <Show
            when={props.agent.builtin}
            fallback={
              <IconButton
                label="Delete"
                icon={Delete02Icon}
                onClick={props.onDelete}
                danger
              />
            }
          >
            <IconButton
              label={resetLabel()}
              icon={Refresh01Icon}
              onClick={props.onReset}
              disabled={!props.changed}
            />
          </Show>
        </RowActions>
        <Switch
          checked={props.agent.enabled}
          onCheckedChange={props.onToggle}
          aria-label={`Show ${props.agent.label} in the launcher`}
        />
      </Show>
    </li>
  );
}
