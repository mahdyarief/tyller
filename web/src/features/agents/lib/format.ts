import { agentSettings } from "./agentStore";

const LABELS: Record<string, string> = {
  claude: "Claude Code",
  codex: "Codex",
  // Its command, which the host also uses as the provider.
  agy: "Antigravity",
  gemini: "Gemini",
  pi: "Pi",
  opencode: "OpenCode",
  grok: "Grok",
  freebuff: "Freebuff",
  openclaude: "OpenClaude",
  commandcode: "CommandCode",
  kilo: "Kilo Code",
};

/** The icon chosen for a custom agent; anything else names its own. */
export function agentIcon(agent: string): string {
  return agentSettings().custom.find((a) => a.id === agent)?.icon ?? agent;
}

export function displayAgent(agent: string): string {
  if (!agent) return "Agent";
  const custom = agentSettings().custom.find((a) => a.id === agent);
  if (custom) return custom.label;
  // A removed agent: its id means nothing to a person.
  if (agent.startsWith("custom-")) return "Agent";
  return (
    LABELS[agent.toLowerCase()] ??
    agent.charAt(0).toUpperCase() + agent.slice(1)
  );
}
