import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const spawned: { args: string[]; payload: Record<string, unknown> }[] = [];
const spawn = (_cli: string, args: string[]) => {
  const call = { args, payload: {} };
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

type Properties = { sessionID: string; [key: string]: unknown };
type Listener = (event: { properties: Properties }) => void;
type Plugin = { tui: (api: unknown) => Promise<void> };

// The plugin ships inside the Rust crate, outside what vite may import; tests
// start in the repository root.
const source = readFileSync("src-tauri/src/modules/agent_kilo_tui.js", "utf8")
  .replace('import { spawn } from "node:child_process";', "")
  .replace("export default", "return");
const plugin = new Function("spawn", source)(spawn) as Plugin;

const parents: Record<string, string | undefined> = {
  root: undefined,
  child: "root",
  other: undefined,
};
let route: { name: string; params?: { sessionID: string } };
const listeners = new Map<string, Listener>();
const emit = (type: string, sessionID: string, more = {}) =>
  listeners.get(type)?.({ properties: { sessionID, ...more } });
const show = (sessionID: string) => {
  route = { name: "session", params: { sessionID } };
};
const start = () =>
  plugin.tui({
    event: {
      on: (type: string, listener: Listener) => listeners.set(type, listener),
    },
    route: {
      get current() {
        return route;
      },
    },
    state: {
      session: {
        get: (id: string) =>
          id in parents ? { id, parentID: parents[id] } : undefined,
      },
    },
  });
const sent = () =>
  spawned.splice(0).map(({ args, payload }) => [args[2], payload.session_id]);

beforeEach(() => {
  spawned.length = 0;
  listeners.clear();
  route = { name: "home" };
  vi.stubEnv("TYLLER_CLI", "/opt/tyller");
  vi.stubEnv("TYLLER_PANE_ID", "3");
});
afterEach(() => vi.unstubAllEnvs());

test("reports the shown root session once per turn, also when it appears late", async () => {
  await start();
  emit("session.turn.open", "root");
  expect(sent()).toEqual([]);
  show("root");
  emit("message.part.updated", "root");
  emit("session.status", "root");
  expect(spawned[0]?.args).toEqual(["hook", "kilo", "UserPromptSubmit"]);
  expect(sent()).toEqual([["UserPromptSubmit", "root"]]);
  emit("session.turn.close", "root", { reason: "completed" });
  expect(sent()).toEqual([["Stop", "root"]]);
});

test("tells an interruption and a failure from an answer", async () => {
  await start();
  show("root");
  const end = (reason: string) => {
    emit("session.turn.open", "root");
    if (reason === "failed")
      emit("session.error", "root", { error: { name: "ApiError" } });
    if (reason === "interrupted")
      emit("session.error", "root", { error: { name: "MessageAbortedError" } });
    spawned.length = 0;
    emit("session.turn.close", "root", {
      reason: reason === "failed" ? "completed" : reason,
    });
    const call = spawned.splice(0)[0];
    return call && [call.args[2], call.payload.aborted];
  };
  expect(end("interrupted")).toEqual(["Stop", true]);
  expect(end("failed")).toEqual(["StopFailure", false]);
  expect(end("error")).toEqual(["StopFailure", false]);
  expect(end("superseded")).toBeUndefined();
  expect(end("completed")).toEqual(["Stop", false]);
});

test("a subagent and another terminal's session are never reported", async () => {
  await start();
  show("root");
  for (const id of ["child", "other", "unknown"]) {
    emit("session.turn.open", id);
    emit("permission.asked", id === "child" ? "other" : id);
    emit("session.turn.close", id, { reason: "completed" });
  }
  expect(sent()).toEqual([]);
  // Looking at the subagent still means the root conversation.
  show("child");
  emit("session.turn.open", "root");
  emit("permission.asked", "child");
  expect(sent()).toEqual([
    ["UserPromptSubmit", "root"],
    ["Notification", "root"],
  ]);
});

test("does nothing outside a Tyller pane", async () => {
  vi.stubEnv("TYLLER_PANE_ID", "");
  await start();
  expect(listeners.size).toBe(0);
});
