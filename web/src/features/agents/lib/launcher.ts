export const AGENT_LAUNCHERS = [
  {
    id: "claude",
    label: "Claude",
    supportsHooks: true,
  },
  {
    id: "codex",
    label: "Codex",
    supportsHooks: true,
  },
  {
    id: "gemini",
    label: "Gemini",
    supportsHooks: true,
  },
  {
    id: "pi",
    label: "Pi",
    supportsHooks: true,
  },
  {
    id: "opencode",
    label: "OpenCode",
    supportsHooks: false,
  },
  {
    id: "grok",
    label: "Grok",
    supportsHooks: false,
  },
  {
    id: "openclaude",
    label: "OpenClaude",
    supportsHooks: true,
  },
  {
    id: "commandcode",
    label: "CommandCode",
    supportsHooks: true,
  },
  {
    id: "kilo",
    label: "Kilo Code",
    supportsHooks: false,
  },
] as const;

export type AgentLauncherId = (typeof AGENT_LAUNCHERS)[number]["id"];
export type AgentInstanceCount = 1 | 2 | 3 | 4;

export type AgentLaunchRequest = {
  agent: AgentLauncherId;
  command: string;
  instances: AgentInstanceCount;
  /** Install the agent's hooks first; defaults to what the launcher supports. */
  hooks?: boolean;
};

const MAX_AGENT_COMMAND_LENGTH = 256;
const CONTROL_CHARACTERS = /[\u0000-\u001f\u007f]/;

export type AgentCommandValidation =
  | { ok: true; command: string }
  | { ok: false; error: string };

export function validateAgentLaunchCommand(
  value: unknown,
): AgentCommandValidation {
  if (typeof value !== "string") {
    return { ok: false, error: "Enter a start command." };
  }
  const command = value.trim();
  if (!command) return { ok: false, error: "Enter a start command." };
  if (command.length > MAX_AGENT_COMMAND_LENGTH) {
    return {
      ok: false,
      error: `Keep the command under ${MAX_AGENT_COMMAND_LENGTH} characters.`,
    };
  }
  if (CONTROL_CHARACTERS.test(command)) {
    return { ok: false, error: "Use a single-line command." };
  }
  return { ok: true, command };
}

export function findAgentLauncher(id: AgentLauncherId) {
  return AGENT_LAUNCHERS.find((agent) => agent.id === id) ?? AGENT_LAUNCHERS[0];
}
