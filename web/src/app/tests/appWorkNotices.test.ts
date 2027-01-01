import { createAppWorkNotices, workView } from "@/app/appWorkNotices";
import type { WorkNotice } from "@/core/commands";
import { workNotices } from "@/features/agents/workNotices";
import {
  coordinatorUrl,
  pendingTurn,
  showChat,
} from "@/features/orchestration/coordinatorTab";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  openSpaceWindow: vi.fn().mockResolvedValue(null),
  focusSpaceWindow: vi.fn().mockResolvedValue(null),
  emitTo: vi.fn().mockResolvedValue(null),
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/event", () => native);
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/app/close", () => ({ reportError: vi.fn() }));

type App = Parameters<typeof createAppWorkNotices>[0];

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

const notice = (spaceId: string, task: number | null, revision = 2) =>
  ({
    id: spaceId + (task ?? "chat"),
    spaceId,
    task,
    activationEpoch: 1,
    revision,
    at: 50,
    kind: "attention",
    group: "needs",
    label: "Question",
    spaceName: spaceId,
    title: "Choose",
    read: false,
  }) as WorkNotice;

function setup(remote = false, windowLabel = "main") {
  const [current, setCurrent] = createSignal("a");
  const act = vi.fn();
  const openChat = vi.fn();
  const openChatTask = vi.fn();
  const [epoch, setEpoch] = createSignal(1);
  const [boot, setBoot] = createSignal("boot");
  const [rows, setRows] = createSignal<WorkNotice[]>([]);
  const [ready, setReady] = createSignal(true);
  const [allowed, setAllowed] = createSignal(true);
  const context = ({ id }: { id: string }) => ({
    key: JSON.stringify([boot(), id, epoch()]),
    enabled: allowed(),
    spaceId: id,
    activationEpoch: epoch(),
  });
  const switchRemoteSpace = vi.fn();
  const app = {
    agentsContext: () => context({ id: current() }),
    spaceContext: context,
    remote,
    native: !remote,
    windowLabel,
    switchRemoteSpace,
    board: () => undefined,
    panelKind: () => undefined,
    active: () => undefined,
    panelCovers: () => false,
    summary: {
      get value() {
        return { work: rows() };
      },
    },
    meta: () => ({ id: current() }),
    space: () => (ready() ? { tabs: [] } : undefined),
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
    const row = notice(spaceId, task);
    setRows([row]);
    flush();
    workNotices.open?.(row);
    flush();
    vi.advanceTimersByTime(1);
    flush();
  };
  const show = (id: string) => {
    setCurrent(id);
    flush();
    vi.advanceTimersByTime(1);
  };
  return {
    act,
    dispose,
    open,
    openChat,
    openChatTask,
    show,
    setAllowed,
    setCurrent,
    setEpoch,
    setBoot,
    setRows,
    setReady,
    switchRemoteSpace,
  };
}

it("opens a task or the chat, first switching to its Space", () => {
  const app = setup();
  app.open("a", 3);
  expect(app.openChatTask).toHaveBeenCalledWith(
    3,
    JSON.stringify(["boot", "a", 1]),
  );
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
      agentsContext: () => ({ spaceId: "a", activationEpoch: 1 }),
      board: () => undefined,
      meta: () => ({ id: "a" }),
      visibleDecisions: () => [],
      panelKind: () => undefined,
      openRun: () => undefined,
      panelRows: () => undefined,
      active: () => ({ kind: "preview", url: coordinatorUrl }),
      panelCovers: () => false,
      ...over,
    } as unknown as App);
  expect(view({})?.chat).toBe(false);
  showChat({ spaceId: "a", activationEpoch: 1, id: "other", revision: 8 });
  flush();
  expect(view({})).toMatchObject({
    spaceId: "a",
    chat: true,
    tasks: false,
    visibleChat: { id: "other" },
  });
  showChat(undefined);
  flush();
  expect(view({ panelKind: () => "agents", panelCovers: () => true })).toEqual({
    spaceId: "a",
    chat: false,
    tasks: true,
    decisions: [],
  });
  // WorkFocus.tasks would acknowledge even tasks that have never been rendered.
  const empty = { spaceId: "a", chat: false, tasks: false, decisions: [] };
  expect(view({ board: () => ({ spaceId: "b" }) })).toEqual(empty);
  expect(view({ board: () => ({}) })).toEqual(empty);
  expect(
    view({
      panelKind: () => "agents",
      openRun: () => ({ taskId: 1, key: "a" }),
    })?.tasks,
  ).toBe(false);
  expect(view({ agentsContext: () => undefined })).toBeUndefined();
});

for (const task of [1, null]) {
  const destination = task ? "task #1" : "chat";
  it.each([
    "back",
    "reactivate",
    "restart",
    "revoke",
    "replace",
    "remove",
    "dispose",
  ])(
    `cancels ${destination} if the destination changes before opening (%s)`,
    (change) => {
      const app = setup();
      app.open("b", task);
      app.setCurrent("b");
      flush();
      if (change === "back") app.setCurrent("a");
      if (change === "reactivate") app.setEpoch(2);
      if (change === "restart") app.setBoot("new");
      if (change === "revoke") app.setAllowed(false);
      if (change === "replace") app.setRows([notice("b", task, 3)]);
      if (change === "remove") app.setRows([]);
      if (change === "dispose") app.dispose();
      flush();
      vi.advanceTimersByTime(1);
      if (change !== "dispose") {
        app.show("b");
        app.dispose();
      }
      expect(app.openChatTask).not.toHaveBeenCalled();
      expect(app.openChat).not.toHaveBeenCalled();
    },
  );

  it(`waits for B and opens only B's ${destination} once despite read updates`, () => {
    const app = setup(true);
    app.open("b", task);
    expect(app.switchRemoteSpace).toHaveBeenCalledWith("b");
    app.setReady(false);
    app.show("b");
    expect(app.openChatTask).not.toHaveBeenCalled();
    expect(app.openChat).not.toHaveBeenCalled();
    app.setReady(true);
    flush();
    app.setRows([{ ...notice("b", task), read: true }]);
    flush();
    vi.advanceTimersByTime(1);
    app.show("a");
    app.show("b");
    if (task)
      expect(app.openChatTask.mock.calls).toEqual([
        [1, JSON.stringify(["boot", "b", 1])],
      ]);
    else expect(app.openChat.mock.calls).toEqual([[]]);
    app.dispose();
  });
}

it("rejects stale toast clicks and activation changes before arrival", () => {
  const app = setup();
  app.setRows([notice("b", 1, 3)]);
  flush();
  workNotices.open?.(notice("b", 1));
  expect(app.act).not.toHaveBeenCalled();
  app.open("b", 1);
  app.setEpoch(2);
  app.show("b");
  expect(app.openChatTask).not.toHaveBeenCalled();
  app.dispose();
});

it("drops the pending navigation after bringing another window forward", () => {
  const app = setup();
  app.open("b", 1);
  app.open("c", 1);
  app.show("c");
  expect(native.openSpaceWindow).toHaveBeenCalledWith("c");
  expect(app.openChatTask).not.toHaveBeenCalled();
  app.dispose();
});

it("does not follow a question revision mutated after the click", () => {
  const app = setup();
  const question = {
    revision: 1,
    question: "Keep it?",
    choices: [],
    confirm: false,
  };
  const row = { ...notice("b", 1), question };
  app.setRows([row]);
  flush();
  workNotices.open?.(row);
  app.setCurrent("b");
  flush();
  question.revision = 2;
  vi.advanceTimersByTime(1);
  expect(app.openChatTask).not.toHaveBeenCalled();
  app.dispose();
});

it("keeps only the newest click and clears the bell on teardown", () => {
  const app = setup();
  const first = notice("b", 1);
  const second = notice("b", 2);
  app.setRows([first, second]);
  flush();
  workNotices.open?.(first);
  app.setCurrent("b");
  flush();
  workNotices.open?.(second);
  flush();
  vi.advanceTimersByTime(1);
  expect(app.openChatTask.mock.calls).toEqual([
    [2, JSON.stringify(["boot", "b", 1])],
  ]);
  app.dispose();
  expect(workNotices.open).toBeUndefined();
  expect(workNotices.spaceOf).toBeUndefined();
  expect(vi.getTimerCount()).toBe(0);
});

it("cancels when the person leaves B before its tabs load", () => {
  const app = setup();
  app.open("b", 1);
  app.setReady(false);
  app.show("b");
  app.show("a");
  app.setReady(true);
  app.show("b");
  expect(app.openChatTask).not.toHaveBeenCalled();
  app.dispose();
});

it("exports stable focus identities across Spaces without content or old answers", () => {
  const decision = { revision: 11, question: "private", choices: [] };
  const card = (
    spaceId: string,
    activationEpoch: number,
    revision: number,
  ) => ({
    space: { spaceId, activationEpoch, name: "Private" },
    task: { id: 7, revision, title: "Private", decision },
  });
  const b = card("b", 8, 3);
  const app = {
    board: () => ({ spaceId: "b" }),
    meta: () => ({ id: "a" }),
    visibleDecisions: () => [
      {
        ...b,
        task: { ...b.task, decision: { ...decision, answer: "Private" } },
      },
      card("a", 4, 12),
      card("c", 1, NaN),
    ],
  } as unknown as App;
  expect(workView(app)).toEqual({
    spaceId: "a",
    chat: false,
    tasks: false,
    decisions: [
      {
        spaceId: "a",
        activationEpoch: 4,
        task: 7,
        revision: 12,
        questionRevision: 11,
      },
      { spaceId: "b", activationEpoch: 8, task: 7, revision: 3 },
    ],
  });
});

it.each(["waiting", "same", "replacement"])(
  "keeps a restored row navigable only for its own question (%s)",
  (mode) => {
    const app = setup();
    const saved = { ...notice("b", 1), restoredQuestionRevision: 2 };
    app.setRows([saved]);
    flush();
    workNotices.open?.(saved);
    flush();
    expect(app.act).toHaveBeenCalledWith({ kind: "switchSpace", spaceId: "b" });
    if (mode !== "waiting")
      app.setRows([
        {
          ...notice("b", 1),
          question: {
            revision: mode === "same" ? 2 : 3,
            question: "Which?",
            choices: [],
            confirm: false,
          },
        },
      ]);
    app.show("b");
    if (mode === "replacement") expect(app.openChatTask).not.toHaveBeenCalled();
    else
      expect(app.openChatTask.mock.calls).toEqual([
        [1, JSON.stringify(["boot", "b", 1])],
      ]);
    app.dispose();
  },
);

it("passes only the current destination to its desktop window and rejects replaced rows", async () => {
  const focus = vi.spyOn(window, "focus").mockImplementation(() => {});
  const main = setup();
  main.open("c", null);
  await Promise.resolve();
  const [label, event, target] = native.emitTo.mock.calls.at(-1) ?? [];
  expect([label, event]).toEqual(["space-c", "work:open"]);
  expect(target.row.title).toBeUndefined();
  const child = setup(false, "space-c");
  child.show("c");
  const receive = native.listen.mock.calls.at(-1)?.[1];
  child.setRows([notice("c", null, 3)]);
  flush();
  receive({ payload: target });
  flush();
  vi.advanceTimersByTime(1);
  expect(child.openChat).not.toHaveBeenCalled();
  child.setRows([notice("c", null)]);
  flush();
  receive({ payload: target });
  flush();
  vi.advanceTimersByTime(1);
  flush();
  expect(child.openChat).toHaveBeenCalledOnce();
  expect(pendingTurn()).toMatchObject({
    spaceId: "c",
    activationEpoch: 1,
    revision: 2,
  });
  expect(focus).toHaveBeenCalledOnce();
  child.open("a", 7);
  await Promise.resolve();
  expect(native.emitTo).toHaveBeenCalledWith(
    "main",
    event,
    expect.objectContaining({ row: expect.objectContaining({ task: 7 }) }),
  );
  child.dispose();
  main.dispose();
});

it("routes a paired click locally even when desktop has a separate Space window", () => {
  const app = setup(true);
  app.open("c", null);
  app.show("c");
  expect(app.openChat).toHaveBeenCalledOnce();
  expect(pendingTurn()).toMatchObject({ spaceId: "c", revision: 2 });
  expect(native.emitTo).not.toHaveBeenCalled();
  app.dispose();
});

it("forgets cross-window clicks superseded before focus finishes", async () => {
  const main = setup();
  main.open("c", null);
  main.open("c", 1);
  await Promise.resolve();
  expect(native.emitTo).toHaveBeenCalledOnce();
  expect(native.emitTo.mock.calls[0][2].row.task).toBe(1);
  main.dispose();
});

it("withholds Home from focus for both desktop and paired views during a bell lookup", () => {
  const app = {
    board: () => undefined,
    agentsContext: () => ({ spaceId: "focus", activationEpoch: 1 }),
    active: () => ({ kind: "preview", url: coordinatorUrl }),
    panelCovers: () => false,
    panelKind: () => undefined,
  } as unknown as App;
  showChat({
    spaceId: "focus",
    activationEpoch: 1,
    id: "base",
    revision: 17,
    locating: true,
  });
  flush();
  expect(workView(app)?.chat).toBe(false);
  expect(workView(app)?.visibleChat).toBeUndefined();
  showChat({ spaceId: "focus", activationEpoch: 1, id: "next", revision: 17 });
  flush();
  expect(workView(app)?.visibleChat?.id).toBe("next");
  showChat(undefined);
  flush();
});
