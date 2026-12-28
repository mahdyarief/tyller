import { setWelcomeSeen } from "@/app/welcomeSeen";
import { type AgentProfile, addCustomAgent, agentSettings, canAddCustomAgent, canChangeAgents, connectAgentSettings, moveAgent, newCustomAgentId, removeCustomAgent, resetAgent, resolveAgentProfiles, saveAgentSettings, updateAgent } from "@/features/agents";
import { AUTO_BRIEF } from "@/features/agents/lib/profiles";
import { Button } from "@/ui/button";
import { Switch } from "@/ui/switch";
import { Icon } from "@/ui/icon";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import { CARD, SectionHeader, SettingGroup, SettingRow, OnOff } from "./SettingsForm";
import { AgentRow } from "./CliAgentRow";
import { PermissionFields } from "./PermissionFields";
import { AgentDialog } from "./CliAgentDialog";

/**
 * The CLI agents the launcher offers. Each is a command Tyller types into a
 * new terminal, so aliases, flags and the shell's PATH all apply.
 */
export function CliAgentsSection() {
  connectAgentSettings();
  // Agent commands run on the host; a paired device needs full access to change them.
  const readOnly = !canChangeAgents();
  const agents = createMemo(() => resolveAgentProfiles(agentSettings()));
  const [editing, setEditing] = createSignal<AgentProfile | null>(null);
  const save = saveAgentSettings;
  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="CLI Agents"
        description="Agents you can start in a new terminal, and the command for each."
      />
      <SettingGroup title="Default permissions" plain>
        <div class={CARD}>
          <div class="p-3">
            <PermissionFields value={agentSettings()} disabled={readOnly}
              change={(patch) => save({ ...agentSettings(), ...patch })} />
          </div>
        </div>
      </SettingGroup>
      <SettingGroup
        title="Agents"
        note={
          <span role={readOnly ? "note" : undefined}>
            {readOnly
              ? "This device needs full access to change agents. Set it on the computer running Tyller."
              : "Commands run in your shell as if you typed them."}
          </span>
        }
        plain
        action={
          <Show when={!readOnly}>
            <span class="flex items-center gap-1.5">
            <Button
              variant="ghost"
              title="Shows which built-in agents are on this computer"
              onClick={() => setWelcomeSeen(false)}
            >
              Check agents
            </Button>
            <Button
              variant="outline"
              disabled={
                agentSettings().builtins.length === 0 ||
                !canAddCustomAgent(agentSettings())
              }
              onClick={() =>
                setEditing({
                  id: newCustomAgentId(),
                  label: "",
                  command: "",
                  enabled: true,
                  integration: null,
                  icon: "agent",
                  brief: AUTO_BRIEF,
                  modelFlag: null,
                  workspaceCommands: {},
                  builtin: false,
                })
              }
            >
              <Icon icon={Add01Icon} size={12} strokeWidth={1.75} />
              Add agent
            </Button>
            </span>
          </Show>
        }
      >
        <ul class={CARD}>
          <For each={agents()}>
            {(agent, i) => (
              <AgentRow
                agent={agent}
                readOnly={readOnly}
                first={i() === 0}
                last={i() === agents().length - 1}
                changed={
                  agent.builtin &&
                  agentSettings().overrides[agent.id] !== undefined
                }
                onToggle={(enabled) =>
                  save(updateAgent(agentSettings(), agent.id, { enabled }))
                }
                onMove={(by) => save(moveAgent(agentSettings(), agent.id, by))}
                onEdit={() => setEditing(agent)}
                onReset={() => save(resetAgent(agentSettings(), agent.id))}
                onDelete={() =>
                  save(removeCustomAgent(agentSettings(), agent.id))
                }
              />
            )}
          </For>
        </ul>
      </SettingGroup>
      <div class={CARD}>
        <SettingRow label="Check for updates daily" description="Check enabled agents in the background. Updates only run when you choose them.">
          <Show when={!readOnly} fallback={<OnOff on={!agentSettings().disableDailyChecks} />}>
            <Switch
              aria-label="Check for updates daily"
              checked={!agentSettings().disableDailyChecks}
              onCheckedChange={(on) => save({ ...agentSettings(), disableDailyChecks: !on })}
            />
          </Show>
        </SettingRow>
      </div>
      <Show when={editing()} keyed>
        {(agent) => {
          const isNew = !agents().some((a) => a.id === agent.id);
          return (
            <AgentDialog
              agent={agent}
              isNew={isNew}
              onClose={() => setEditing(null)}
              onSave={(next) => {
                const settings = agentSettings();
                save(
                  isNew
                    ? addCustomAgent(settings, {
                        id: next.id,
                        label: next.label,
                        command: next.command,
                        arguments: next.arguments?.trim() || undefined,
                        enabled: true,
                        integration: next.integration,
                        icon: next.icon,
                        brief: next.brief,
                        modelFlag: next.modelFlag,
                        workspaceCommands: next.workspaceCommands,
                      })
                    : updateAgent(settings, next.id, {
                        label: next.label,
                        command: next.command,
                        arguments: next.arguments?.trim() || undefined,
                        brief: next.brief,
                        modelFlag: next.modelFlag,
                        workspaceCommands: next.workspaceCommands,
                        ...(next.builtin
                          ? { interactive: next.interactive, workers: next.workers }
                          : { integration: next.integration, icon: next.icon }),
                      }),
                );
                setEditing(null);
              }}
            />
          );
        }}
      </Show>
    </div>
  );
}
