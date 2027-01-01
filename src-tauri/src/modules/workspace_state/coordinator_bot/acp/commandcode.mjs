// Loaded with `commandcode --mod`. Puts Tyller's rules into the system prompt.
// CommandCode's own prompt is for a coding session: it demands a sentence before
// every tool call and work without stopping. Those sections go, the rest stays
// (safety, git, AGENTS.md, skills, tools). The CLI offers no switch for a section,
// so they are named here. One that is gone was renamed: the host logs it.
import { readFileSync, writeFileSync } from "node:fs";

const file = (name) => new URL(name, import.meta.url);
const CODING = [
  "role", "tone_and_style", "response_format", "approach", "decision_making", "output_format",
  "doing_tasks", "explore_agent_detection", "plan_mode_guidance", "explore_agent",
];

export function assistant(system, rules, missing = []) {
  const at = system.indexOf(rules);
  if (at < 0) return system;
  let base = system.slice(0, at);
  for (const name of CODING) {
    const rest = base.replace(new RegExp(`^<${name}>\\n[^]*?^</${name}>\\s*`, "m"), "");
    if (rest === base) missing.push(name);
    base = rest;
  }
  return base + system.slice(at);
}

export default function (cmd) {
  const rules = readFileSync(file("rules.txt"), "utf8");
  // Tells the host that this version loads mods. The Limited mount is read-only.
  const report = (missing) => {
    try {
      writeFileSync(file("loaded"), missing.join(" "));
    } catch {}
  };
  cmd.hooks({
    appendSystemPrompt: () => rules,
    transformSystemPrompt: ({ system }) => {
      const missing = [];
      const sent = assistant(system, rules, missing);
      report(missing);
      return sent;
    },
  });
  report([]);
}
