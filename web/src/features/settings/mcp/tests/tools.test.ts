import {
  DEFAULT_AGENT_SETTINGS,
  resolveAgentProfiles,
} from "@/features/agents";
import { hostBuiltins } from "@/features/agents/tests/hostAgents";
import { expect, it } from "vitest";
import { toolAgent, toolTargets, toolRows, differences } from "../tools";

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
    kilo: "kilo",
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

it("uses host groups even when redacted arguments and options look equal", () => {
  const entry = { command: "node", present: ["command", "args"], group: 1 };
  const [row] = toolRows([
    { agent: "claude", file: "a", servers: { docs: entry } },
    { agent: "codex", file: "b", servers: { docs: { ...entry, group: 2 } } },
    { agent: "opencode", file: "c", servers: { docs: entry } },
  ]);
  expect(row.variants.map((variant) => variant.agents)).toEqual([
    ["claude", "opencode"],
    ["codex"],
  ]);
  expect(differences(row.variants)).toEqual([]);
  row.variants[1].entry = {
    command: "node",
    present: ["command"],
    other: true,
    differences: { 1: ["args", "other"] },
    group: 2,
  };
  expect(differences(row.variants)).toEqual(["arguments", "other options"]);
});
