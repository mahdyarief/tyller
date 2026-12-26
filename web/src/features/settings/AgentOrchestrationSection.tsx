import { commands, type Stamp, type WorkspaceEnv } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { hasFullAccess, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { Select } from "@/ui/select";
import { Switch } from "@/ui/switch";
import { invoke } from "@tauri-apps/api/core";
import {
  createEffect,
  createSignal,
  Loading,
  lazy,
  onSettled,
  Show,
} from "solid-js";
import {
  OnOff,
  SectionHeader,
  SettingGroup,
  SettingRow,
  SettingsError,
} from "./SettingsForm";

const McpManager = lazy(() => import("./mcp/McpManager"));
type Target = {
  mcpAvailable?: boolean;
  root?: string | null;
  env?: WorkspaceEnv;
  id: string;
  name: string;
  orchestration?: {
    enabled: boolean;
    revision: number;
    activationEpoch: number;
  };
  orchestrationManage?: boolean;
};
type Snapshot = { activeId: string | null; spaces: Target[]; stamp: Stamp };

export function AgentOrchestrationSection() {
  const remote = isRemoteWorkspace();
  const topic = remote
    ? (useTopic("workspace") as { value?: Snapshot })
    : undefined;
  const [local, setLocal] = createSignal<Snapshot>();
  const [selected, select] = createSignal<string>();
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const snapshot = () => (topic ? topic.value : local());
  const target = () =>
    snapshot()?.spaces.find((space) => space.id === selected());
  const mcpSpace = () => {
    const space = target();
    if (!space) return undefined;
    if (!remote) return space.mcpAvailable ? space.id : undefined;
    if (!hasFullAccess() || space.env?.kind !== "local") return undefined;
    return space.root ? space.id : undefined;
  };
  const note = () =>
    target() && !target()?.orchestrationManage
      ? "This device needs permission to manage orchestration in this workspace."
      : "Turn on Agent Orchestration to show Agents in this workspace.";
  let generation = 0;
  async function refresh() {
    const current = ++generation;
    try {
      const value = await invoke<Snapshot>("orchestration_settings_snapshot");
      if (current === generation) setLocal(value);
    } catch (e) {
      if (current !== generation) return;
      setLocal(undefined);
      setError(errorMessage(e));
    }
  }
  onSettled(() => {
    if (remote) return;
    void refresh();
    const focus = () => void refresh();
    window.addEventListener("focus", focus);
    return () => {
      generation++;
      window.removeEventListener("focus", focus);
    };
  });
  // Pin the original Space even if the active terminal changes underneath Settings.
  createEffect(
    () => snapshot()?.activeId,
    (id) => {
      if (id) select((previous) => previous ?? id);
    },
  );
  async function toggle(enabled: boolean) {
    const space = target();
    const control = space?.orchestration;
    const base = snapshot()?.stamp;
    if (!space?.orchestrationManage || !control || !base || saving()) return;
    setSaving(true);
    setError("");
    try {
      await commands.workspaceCommand(
        {
          kind: "setOrchestration",
          spaceId: space.id,
          expectedRevision: control.revision,
          activationEpoch: control.activationEpoch,
          enabled,
        },
        base,
      );
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      if (!remote) await refresh();
      setSaving(false);
    }
  }
  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="Agent Orchestration"
        description="Let one agent give work to others. Off in every new workspace."
      />
      <SettingGroup title="Workspace" note={note()}>
        <SettingRow label="Workspace">
          <Select
            label="Workspace"
            class="w-44 max-w-full"
            value={target()?.id ?? ""}
            options={[
              { value: "", label: "Select a workspace", disabled: true },
              ...(snapshot()?.spaces ?? []).map((space) => ({
                value: space.id,
                label: space.name,
              })),
            ]}
            disabled={saving() || !snapshot()?.spaces.length}
            onChange={(id) => {
              select(id);
              setError("");
            }}
          />
        </SettingRow>
        <Show
          when={target()}
          fallback={
            <p
              role="status"
              class="px-3 py-2 text-[11px] text-muted-foreground"
            >
              Select an available workspace.
            </p>
          }
        >
          <SettingRow
            label="Agent Orchestration"
            description="Turning it off cancels waiting work. Running terminals stay open."
          >
            <Show
              when={target()?.orchestrationManage}
              fallback={
                <OnOff on={target()?.orchestration?.enabled === true} />
              }
            >
              <Switch
                aria-label={`Agent Orchestration for ${target()?.name}`}
                checked={target()?.orchestration?.enabled === true}
                disabled={
                  saving() || !snapshot()?.stamp || !target()?.orchestration
                }
                onCheckedChange={(value) => void toggle(value)}
              />
            </Show>
          </SettingRow>
        </Show>
      </SettingGroup>
      <SettingsError message={error()} />
      <Show when={mcpSpace()} keyed>
        {(spaceId) => (
          <Loading>
            <McpManager spaceId={spaceId} />
          </Loading>
        )}
      </Show>
    </div>
  );
}
