import {
  DEFAULT_AGENT_SETTINGS,
  resolveAgentProfiles,
} from "@/features/agents";
import { hostBuiltins } from "@/features/agents/tests/hostAgents";
import { expect, it } from "vitest";
import { toolAgent, toolTargets } from "../tools";

const agents = resolveAgentProfiles({
  ...DEFAULT_AGENT_SETTINGS,
  builtins: hostBuiltins,
});

it("gives OpenClaude and CommandCode the project file of Claude", () => {
  const files = Object.fromEntries(agents.map((a) => [a.id, toolAgent(a)]));
  expect(files).toEqual({
    claude: "claude",
    codex: "codex",
    antigravity: "antigravity",
    pi: undefined,
    opencode: "opencode",
    grok: undefined,
    freebuff: "freebuff",
    openclaude: "claude",
    commandcode: "claude",
    kilo: "opencode",
  });
  // The file keeps Claude's icon, whatever the order of the agents is.
  const [target] = toolTargets(
    [{ agent: "claude", file: ".mcp.json" }],
    [...agents].reverse(),
  );
  expect(target).toMatchObject({
    icon: "claude",
    label: "CommandCode, OpenClaude, Claude",
    commands: ["commandcode", "openclaude", "claude"],
  });
});
