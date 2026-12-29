import { readFileSync } from "node:fs";
import { expect, test, vi } from "vitest";

type Hooks = {
  appendSystemPrompt: () => string;
  transformSystemPrompt: (round: { system: string }) => string;
};

// The mod ships inside the Rust crate, outside what vite may import; tests
// start in the repository root.
const source = readFileSync(
  "src-tauri/src/modules/workspace_state/coordinator_bot/acp/rules.mjs",
  "utf8",
)
  .replace(/^import .*$/m, "")
  .replaceAll("import.meta.url", '"file:///private/rules.mjs"')
  .replace("export function", "function")
  .replace("export default", "return");

const RULES = "You are the Coordinator.\n<approach>\nTyller's own text\n</approach>";

function load(writeFileSync = vi.fn()) {
  const hooks = vi.fn<(hooks: Hooks) => void>();
  new Function("readFileSync", "writeFileSync", source)(() => RULES, writeFileSync)({ hooks });
  return hooks.mock.calls[0][0];
}

test("the rules replace the coding sections and keep everything else", () => {
  const { appendSystemPrompt, transformSystemPrompt } = load();
  const kept = "<security_policy>\nSafe\n</security_policy>\n\n<instructions>\nAGENTS.md\n</instructions>\n\n";
  const system =
    "<role>\nYou write code\n</role>\n\n\n" +
    "<output_format>\nMANDATORY: explain before tool calls\n</output_format>\n\n" +
    `${kept}${appendSystemPrompt()}\n\n# Additional tools\n\n- mcp__tyller__task_list{}`;
  const sent = transformSystemPrompt({ system });
  expect(sent).toBe(`${kept}${RULES}\n\n# Additional tools\n\n- mcp__tyller__task_list{}`);
  // The prompt cache needs the same bytes in every round.
  expect(transformSystemPrompt({ system })).toBe(sent);
});

test("a prompt without the rules is left alone", () => {
  const system = "<role>\nHelper\n</role>";
  expect(load().transformSystemPrompt({ system })).toBe(system);
});

test("a read-only mount does not stop the mod", () => {
  const refuse = vi.fn(() => {
    throw Error("EROFS");
  });
  expect(load(refuse).appendSystemPrompt()).toBe(RULES);
  expect(refuse).toHaveBeenCalled();
});
