import type { AgentVersion } from "@/core/bindings";
import { invoke } from "@tauri-apps/api/core";
import { createRoot, createSignal, onSettled, Show } from "solid-js";
import { InstallAgent } from "./InstallAgent";

export { InstallAgent };

import type { AgentProfile } from "./lib/profiles";

// Check agents can be open over Settings. Keep both rows in sync.
const [versions, setVersions] = createRoot(() =>
  createSignal<Record<string, AgentVersion | null>>({}),
);

export function AgentRelease(props: {
  agent: AgentProfile;
  refresh?: boolean;
  readOnly: boolean;
  onChecked: (found: boolean | null) => void;
}) {
  const key = () => props.agent.id;
  const version = () => versions()[key()];
  async function check(refresh: boolean) {
    const agent = key();
    const result = await invoke<AgentVersion | null>("agent_version", { agent, refresh }).catch(() => null);
    setVersions((prev) => ({ ...prev, [agent]: result }));
  }
  onSettled(() => { void check(!!props.refresh); });
  const offer = () => {
    const row = version();
    return row?.update && row.command && !props.readOnly
      ? { target: row.update, command: row.command }
      : null;
  };
  return (
    <>
      <Show when={version()?.installed}>
        <span class="max-w-full truncate text-[11px] text-muted-foreground">{version()?.installed}</span>
      </Show>
      <Show when={offer()}>
        {(update) => (
          <InstallAgent
            agent={props.agent}
            command={props.agent.command}
            update={update()}
            onChecked={(found) => {
              props.onChecked(found);
              if (found) void check(true);
            }}
          />
        )}
      </Show>
    </>
  );
}
