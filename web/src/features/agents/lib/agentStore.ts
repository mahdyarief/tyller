// The CLI agents the launcher offers (Settings > CLI Agents). The host keeps
// them; this mirrors its `cliAgents` setting and moves over what an older
// release kept in this origin's localStorage.
import {
  commands,
  type CliAgentsPatch_Deserialize,
  type Settings_Serialize,
} from "@/core/commands";
import {
  getRemoteContext,
  hasFullAccess,
  isRemoteWorkspace,
} from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { toast } from "@/ui/toast";
import { createEffect, createRoot, createSignal } from "solid-js";
import {
  type AgentSettings,
  DEFAULT_AGENT_SETTINGS,
  normalizeAgentSettings,
  updateAgent,
} from "./profiles";

export const AGENT_SETTINGS_KEY = "tyller.dy.agents";

type HostSettings = Pick<
  Settings_Serialize,
  "cliAgents" | "agentLaunchCommands"
> & { revision: number };

const [settings, setSettings] = createRoot(() =>
  createSignal<AgentSettings>(DEFAULT_AGENT_SETTINGS),
);
export const agentSettings = settings;

let host: HostSettings | undefined;
let saving = 0;
let saved = 0;
let moved = false;
let queue: Promise<unknown> = Promise.resolve();

/** What this browser holds from before the host kept the list. */
function kept(): AgentSettings | null {
  try {
    const raw = localStorage.getItem(AGENT_SETTINGS_KEY);
    return raw ? normalizeAgentSettings(JSON.parse(raw)) : null;
  } catch {
    return null;
  }
}

/** Commands edited in the launcher before profiles existed. `gemini` is
 * skipped: that slot now starts Antigravity (`agy`), not the Gemini CLI. */
function fromLaunchCommands({
  cliAgents: { builtins },
  agentLaunchCommands,
}: HostSettings): AgentSettings {
  let next: AgentSettings = { ...DEFAULT_AGENT_SETTINGS, builtins };
  for (const [id, command] of Object.entries(agentLaunchCommands))
    if (id !== "gemini") next = updateAgent(next, id, { command });
  return next;
}

/** One save at a time, so an older list never lands after a newer one. */
function send(next: AgentSettings, migrate: boolean): Promise<void> {
  const { overrides, custom, order } = next;
  const cliAgents = {
    stored: { overrides, custom, order, disableDailyChecks: next.disableDailyChecks },
    migrate,
  } as CliAgentsPatch_Deserialize;
  saving += 1;
  const save = queue.then(async () => {
    try {
      saved = await commands.settingsUpdate({ cliAgents }, true);
      // The host has them on disk: the browser's copy is no longer needed.
      localStorage.removeItem(AGENT_SETTINGS_KEY);
    } finally {
      saving -= 1;
    }
  });
  queue = save.catch(() => {});
  return save.finally(show);
}

/** Shows the host's list, unless a newer edit of ours is on its way to it. */
function show() {
  if (!host || saving > 0 || host.revision < saved) return;
  const { builtins, stored } = host.cliAgents;
  if (stored) {
    setSettings({ ...stored, builtins } as AgentSettings);
    return;
  }
  const remote = isRemoteWorkspace();
  const own = remote ? null : kept();
  const next = own ? { ...own, builtins } : fromLaunchCommands(host);
  setSettings(next);
  if (remote || moved) return;
  if (!own && Object.keys(next.overrides).length === 0) return;
  moved = true;
  void send(next, true).catch((error) =>
    // The browser's copy stays and is offered again on the next start.
    console.warn("Could not move the CLI agents to the host", error),
  );
}

/** Follows the host's list for as long as the calling owner lives. */
export function connectAgentSettings(): void {
  const topic = useTopic("settings") as { value?: HostSettings };
  createEffect(
    () => {
      const value = topic.value;
      if (!value?.cliAgents) return undefined;
      // A string, so any nested change is seen and unrelated ones are not.
      return JSON.stringify({
        cliAgents: value.cliAgents,
        agentLaunchCommands: value.agentLaunchCommands,
        revision: value.revision,
      });
    },
    (value) => {
      if (!value) return;
      host = JSON.parse(value) as HostSettings;
      show();
    },
  );
}

/** Desktop, or a paired `/app/` device with full access (input, tabs, app). */
export function canChangeAgents(): boolean {
  if (!getRemoteContext()) return true;
  return hasFullAccess();
}

/** Changes agents when this device may; other `/app/` devices only read them. */
export function saveAgentSettings(next: AgentSettings): void {
  if (!canChangeAgents()) return;
  setSettings(next);
  void send(next, false).catch((error) =>
    toast.error(
      `Could not save the CLI agents: ${
        error instanceof Error
          ? error.message
          : Object.values(error ?? {}).join(" ")
      }`,
    ),
  );
}
