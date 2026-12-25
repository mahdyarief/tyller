import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const spawned: { args: string[]; payload: unknown }[] = [];
const spawn = (_cli: string, args: string[]) => {
  const call = { args, payload: undefined as unknown };
  spawned.push(call);
  return {
    on: () => undefined,
    stdin: {
      on: () => undefined,
      end: (text: string) => {
        call.payload = JSON.parse(text);
      },
    },
  };
};

type Listener = (event: { details: { type: string; data: object } }) => void;
type Plugin = { setup: (context: unknown) => (() => void) | undefined };

// The plugin ships inside the Rust crate, outside what vite may import; tests
// start in the repository root.
const source = readFileSync(
  "src-tauri/src/modules/agent_opencode_tui.js",
  "utf8",
)
  .replace('import { spawn } from "node:child_process";', "")
  .replace("export default", "return");
const plugin = new Function("spawn", source)(spawn) as Plugin;

const parents: Record<string, string | undefined> = {
  root: undefined,
  child: "root",
  other: undefined,
};
let route: { type: string; sessionID?: string };
let emit: (type: string, sessionID: string) => void;

const start = () => {
  let listener: Listener | undefined;
  plugin.setup({
    ui: { router: { current: () => route } },
    data: {
      listen: (next: Listener) => {
        listener = next;
        return () => undefined;
      },
      session: {
        get: (id: string) =>
          id in parents ? { id, parentID: parents[id] } : undefined,
        root: (id: string) => parents[id] ?? id,
      },
    },
  });
  emit = (type, sessionID) =>
    listener?.({ details: { type, data: { sessionID } } });
};
const sent = () =>
  spawned
    .splice(0)
    .map(({ args, payload }) => [
      args[2],
      (payload as { session_id: string }).session_id,
    ]);

beforeEach(() => {
  spawned.length = 0;
  route = { type: "home" };
  vi.stubEnv("TYLLER_CLI", "/opt/tyller");
  vi.stubEnv("TYLLER_PANE_ID", "3");
});
afterEach(() => vi.unstubAllEnvs());

test("reports the shown root session once per turn, also when it appears late", () => {
  start();
  emit("session.execution.started", "root");
  expect(sent()).toEqual([]);
  route = { type: "session", sessionID: "root" };
  emit("session.step.started", "root");
  emit("session.step.started", "root");
  expect(sent()).toEqual([["UserPromptSubmit", "root"]]);
  emit("session.execution.succeeded", "root");
  expect(sent()).toEqual([["Stop", "root"]]);
});

test("a subagent and another terminal's session are never reported", () => {
  start();
  route = { type: "session", sessionID: "root" };
  for (const id of ["child", "other", "unknown"]) {
    emit("session.execution.started", id);
    emit("session.execution.succeeded", id);
  }
  expect(sent()).toEqual([]);
  // Looking at the subagent still means the root conversation.
  route = { type: "session", sessionID: "child" };
  emit("session.execution.started", "root");
  emit("permission.asked", "child");
  expect(sent()).toEqual([
    ["UserPromptSubmit", "root"],
    ["Notification", "root"],
  ]);
});

test("a new session in the same terminal is reported with its own id", () => {
  start();
  route = { type: "session", sessionID: "root" };
  emit("session.execution.started", "root");
  route = { type: "session", sessionID: "other" };
  emit("session.execution.started", "other");
  expect(sent()).toEqual([
    ["UserPromptSubmit", "root"],
    ["UserPromptSubmit", "other"],
  ]);
});

test("does nothing outside a Tyller pane", () => {
  vi.stubEnv("TYLLER_PANE_ID", "");
  start();
  route = { type: "session", sessionID: "root" };
  emit("session.execution.started", "root");
  expect(sent()).toEqual([]);
});
