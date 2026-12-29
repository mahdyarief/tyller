import { createAppWorkNotices, workView } from "@/app/appWorkNotices";
import type { WorkNotice } from "@/core/commands";
import { workNotices } from "@/features/agents/workNotices";
import { coordinatorUrl } from "@/features/orchestration/coordinatorTab";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  openSpaceWindow: vi.fn().mockResolvedValue(null),
}));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/app/close", () => ({ reportError: vi.fn() }));

type App = Parameters<typeof createAppWorkNotices>[0];

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function setup() {
  const [current, setCurrent] = createSignal("a");
  const act = vi.fn();
  const openChat = vi.fn();
  const openChatTask = vi.fn();
  const app = {
    agentsContext: () => ({ spaceId: current() }),
    meta: () => ({ id: current() }),
    space: () => ({ tabs: [] }),
    workspace: () => ({
      spaces: [
        { id: "a", name: "Alpha" },
        { id: "b", name: "Beta" },
        { id: "c", name: "Own", view: "space-c" },
      ],
      panes: [{ tabId: 4, pane: { spaceId: "b" } }],
    }),
    act,
    openChatTask,
  } as unknown as App;
  const dispose = createRoot((stop) => {
    createAppWorkNotices(app, openChat);
    return stop;
  });
  const open = (spaceId: string, task: number | null) => {
    workNotices.open?.({ spaceId, task } as WorkNotice);
    flush();
    vi.advanceTimersByTime(1);
    flush();
  };
  const show = (id: string) => {
    setCurrent(id);
    flush();
    vi.advanceTimersByTime(1);
  };
  return { act, dispose, open, openChat, openChatTask, show };
}

it("opens a task or the chat, first switching to its Space", () => {
  const app = setup();
  app.open("a", 3);
  expect(app.openChatTask).toHaveBeenCalledWith(3);
  expect(app.act).not.toHaveBeenCalled();
  app.open("b", null);
  expect(app.act).toHaveBeenCalledWith({ kind: "switchSpace", spaceId: "b" });
  expect(app.openChat).not.toHaveBeenCalled();
  app.show("b");
  expect(app.openChat).toHaveBeenCalledTimes(1);
  app.open("c", 1);
  expect(native.openSpaceWindow).toHaveBeenCalledWith("c");
  expect(workNotices.spaceOf?.(4)).toBe("Beta");
  app.dispose();
});

it("forgets a row whose Space did not come up in time", () => {
  const app = setup();
  app.open("b", 2);
  vi.advanceTimersByTime(10_001);
  app.show("b");
  expect(app.openChatTask).not.toHaveBeenCalled();
  app.dispose();
});

it("says which tasks or chat are on screen", () => {
  const view = (over: object) =>
    workView({
      agentsContext: () => ({ spaceId: "a" }),
      board: () => undefined,
      panelKind: () => undefined,
      active: () => ({ kind: "preview", url: coordinatorUrl }),
      drawerMode: () => false,
      ...over,
    } as unknown as App);
  expect(view({})).toEqual({ spaceId: "a", chat: true, tasks: false });
  expect(view({ panelKind: () => "agents", drawerMode: () => true })).toEqual({
    spaceId: "a",
    chat: false,
    tasks: true,
  });
  expect(view({ board: () => ({ spaceId: "b" }) })).toEqual({
    spaceId: "b",
    chat: false,
    tasks: true,
  });
  expect(view({ agentsContext: () => undefined })).toBeUndefined();
});
