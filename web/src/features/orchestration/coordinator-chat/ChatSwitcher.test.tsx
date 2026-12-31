// @vitest-environment jsdom
import type { ChatRequest, SpaceChats_Serialize } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { openTurn, pendingTurn, visibleChat } from "../coordinatorTab";
import type { WorkerSession } from "../WorkerPanel";
import { locateMessage } from "./chatRequest";
import { record, reply } from "./fixtures";

const api = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("@/core/bindings", () => ({
  commands: { coordinatorChat: api.request },
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "session",
}));

const base = "base",
  side = "f".repeat(32);
const chats = (current: string): SpaceChats_Serialize => ({
  current,
  home: base,
  fallback: base,
  revision: 7,
  tasks: { 2: side },
  items: [base, side].map((id) => ({
    id,
    target: null,
    archived: false,
    queued: 0,
    state: null,
  })),
});
function read(id: string) {
  return reply({
    chats: chats(id),
    page: {
      records: [record(1, id === base ? "Left history" : "Right history")],
      nextBefore: null,
    },
  });
}
function mount() {
  return render(() => <CoordinatorChat spaceId="switch" activationEpoch={4} />);
}
function type(value: string) {
  fireEvent.input(screen.getByRole("textbox"), { target: { value } });
  flush();
}
async function menu() {
  fireEvent.click(
    await screen.findByRole("button", { name: /Conversations ·/ }),
  );
  await screen.findByText("Conversations");
}
async function select(n: number) {
  await menu();
  fireEvent.click(await screen.findByText(`Chat ${n}`));
  await screen.findByText(n === 2 ? "Right history" : "Left history");
}
beforeEach(() => {
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (action.kind === "sendMessage")
      return { kind: "accepted", request: action.request, turn: "ok" };
    if (
      action.kind === "createChat" ||
      action.kind === "handoffChat" ||
      action.kind === "locateTurn" ||
      action.kind === "locateMessage"
    )
      return { kind: "located", chatId: side };
    return read(chatId ?? base);
  });
});
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  localStorage.clear();
});
it("keeps drafts and send receipts with their selected conversation", async () => {
  mount();
  await screen.findByText("Left history");
  type("first draft");
  await select(2);
  expect(screen.queryByText("Left history")).toBeNull();
  expect(screen.queryByDisplayValue("first draft")).toBeNull();
  type("second draft");
  await select(1);
  expect(screen.getByDisplayValue("first draft")).toBeTruthy();
  await select(2);
  expect(screen.getByDisplayValue("second draft")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Send" }));
  await waitFor(() =>
    expect(api.request).toHaveBeenCalledWith(
      expect.objectContaining({
        spaceId: "switch",
        chatId: side,
        action: expect.objectContaining({
          kind: "sendMessage",
          text: "second draft",
        }),
      }),
    ),
  );
  await select(1);
  expect(screen.getByDisplayValue("first draft")).toBeTruthy();
});
it("requires the destination before archiving and includes the observed revision", async () => {
  mount();
  await menu();
  fireEvent.click(await screen.findByText("Hand off and archive…"));
  fireEvent.click(await screen.findByText("Cancel"));
  expect(
    api.request.mock.calls.some(([r]) => r.action.kind === "handoffChat"),
  ).toBe(false);
  fireEvent.click(await screen.findByText("Hand off and archive…"));
  fireEvent.click(await screen.findByText("Move to Chat 2"));
  await screen.findByText("Right history");
  expect(
    api.request.mock.calls
      .filter(([r]) => r.action.kind === "handoffChat")
      .map(([r]) => r.action),
  ).toEqual([{ kind: "handoffChat", target: side, revision: 7 }]);
});
it("creates a chat then forgets the selection when activation changes", async () => {
  const [epoch, setEpoch] = createSignal(4);
  render(() => <CoordinatorChat spaceId="switch" activationEpoch={epoch()} />);
  await menu();
  fireEvent.click(screen.getByRole("button", { name: "New chat" }));
  await screen.findByText("Right history");
  setEpoch(5);
  flush();
  await waitFor(() =>
    expect(api.request.mock.calls.at(-1)?.[0]).toEqual({
      spaceId: "switch",
      activationEpoch: 5,
      action: { kind: "snapshot" },
    }),
  );
  expect(screen.queryByText("Right history")).toBeNull();
});
it("pins evidence to the host resolution and rejects an unsupported host", async () => {
  const scope = { spaceId: "switch", activationEpoch: 4 };
  const target = { turn: "test", seq: 4 };
  expect(await locateMessage(scope, target)).toEqual({
    ...scope,
    chatId: side,
  });
  api.request.mockResolvedValue(reply());
  await expect(locateMessage(scope, target)).rejects.toThrow();
  mount();
  await screen.findByText("Hello");
  expect(screen.queryByRole("button", { name: /Conversations ·/ })).toBeNull();
});

it("routes a bell click by exact turn sequence and ignores another activation", async () => {
  mount();
  await screen.findByText("Left history");
  openTurn({ spaceId: "switch", activationEpoch: 5, revision: 29 });
  flush();
  expect(
    api.request.mock.calls.some(([r]) => r.action.kind === "locateTurn"),
  ).toBe(false);
  openTurn({ spaceId: "switch", activationEpoch: 4, revision: 31 });
  flush();
  await screen.findByText("Right history");
  expect(api.request).toHaveBeenCalledWith({
    spaceId: "switch",
    activationEpoch: 4,
    action: { kind: "locateTurn", seq: 31 },
  });
});

it("keeps the pending bell destination when a different Home loads first", async () => {
  let finish!: (value: { kind: "located"; chatId: string }) => void;
  const pending = new Promise<{ kind: "located"; chatId: string }>(
    (resolve) => {
      finish = resolve;
    },
  );
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (action.kind === "locateTurn") return pending;
    const value = read(chatId ?? base);
    if (value.kind === "snapshot" && value.snapshot.chats)
      value.snapshot.chats.home = side;
    return value;
  });
  openTurn({ spaceId: "switch", activationEpoch: 4, revision: 101 });
  mount();
  await screen.findByText("Right history");
  finish({ kind: "located", chatId: base });
  await screen.findByText("Left history");
});

it("keeps decisions in their chat and targets Space checks at each task owner", async () => {
  const scope = { bootId: "boot", spaceId: "switch", activationEpoch: 4 };
  const tasks = [1, 2].map((id) => ({
    id,
    title: "Verify",
    createdAt: id,
    revision: 3,
    links: ["#12"],
    status: "needs_you",
    decision: {
      revision: 2,
      question: `Export ${id}?`,
      choices: [],
      confirm: false,
      questions: [
        {
          id: "a",
          revision: 2,
          question: "Format?",
          choices: ["PDF"],
          answer: { selected: ["PDF"] },
        },
        {
          id: "b",
          revision: 2,
          question: `Name ${id}?`,
          choices: [],
          allowText: true,
        },
      ],
    },
  }));
  const session = {
    key: JSON.stringify(["boot", "switch", 4]),
    scope,
    props: { ...scope, name: "Default", openChatTask: vi.fn() },
    catalog: () => ({ tasks }),
    runs: () => [],
  } as unknown as WorkerSession;
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (action.kind === "snapshot")
      return {
        ...read(chatId ?? base),
        wake: {
          waits: [],
          pullRepo: "github.com/o/r",
          canReadPull: true,
          canWait: true,
        },
      };
    return { kind: "changed", change: reply().snapshot.change };
  });
  render(() => (
    <CoordinatorChat {...scope} session={session} toggleTasks={vi.fn()} />
  ));
  await screen.findByText("Name 1?");
  expect(screen.queryByText("Name 2?")).toBeNull();
  expect(
    screen.getAllByLabelText("Space work: 2 open · 2 decisions · 0 waits"),
  ).toHaveLength(1);
  await select(2);
  expect(await screen.findByText("Name 2?")).toBeTruthy();
  expect(screen.queryByText("Name 1?")).toBeNull();
  expect(screen.getAllByText("1 question left")).toHaveLength(1);
  const settings = screen.getByLabelText("Chat settings");
  const checks = screen.getByLabelText(/Checks and waits/);
  const title = checks.closest(".chat-title");
  expect(title?.textContent).toContain("Default");
  expect(title?.contains(settings)).toBe(false);
  expect(settings.closest(".chat-header")?.contains(checks)).toBe(true);
  fireEvent.click(settings);
  await screen.findByText("Memory");
  expect(checks.getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(settings);
  await waitFor(() => expect(screen.queryByText("Memory")).toBeNull());
  const field = screen.getByLabelText("Your answer to Name 2?");
  fireEvent.input(field, { target: { value: "Ledger" } });
  flush();
  fireEvent.click(
    screen.getByRole("button", { name: "Send answer to Name 2?" }),
  );
  await screen.findByText("Answer saved");
  expect(api.request).toHaveBeenCalledWith({
    spaceId: scope.spaceId,
    activationEpoch: 4,
    chatId: side,
    action: {
      kind: "answerTask",
      task: 2,
      revision: 3,
      text: "",
      close: false,
      part: {
        id: "b",
        revision: 2,
        generation: 2,
        selected: [],
        text: "Ledger",
      },
    },
  });
  fireEvent.click(
    await screen.findByRole("button", { name: /Checks and waits/ }),
  );
  for (const task of [1, 2]) {
    const button = await screen.findByRole("button", {
      name: new RegExp(`Check pull request #12 once .* for task #${task}`),
    });
    fireEvent.click(button);
    await waitFor(() =>
      expect(api.request).toHaveBeenCalledWith(
        expect.objectContaining({
          chatId: task === 1 ? base : side,
          action: expect.objectContaining({
            kind: "waitTask",
            task,
            link: "#12",
          }),
        }),
      ),
    );
  }
});

it("uses the last bell selection even if two locators return in reverse order", async () => {
  const scope = { spaceId: "switch", activationEpoch: 4 };
  let release!: (value: { kind: "located"; chatId: string }) => void;
  const late = new Promise<{ kind: "located"; chatId: string }>((resolve) => {
    release = resolve;
  });
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (action.kind === "locateTurn")
      return action.seq === 10 ? late : { kind: "located", chatId: side };
    return read(chatId ?? base);
  });
  mount();
  await screen.findByText("Left history");
  type("local draft");
  openTurn({ ...scope, revision: 10 });
  flush();
  await waitFor(() =>
    expect(api.request).toHaveBeenCalledWith({
      ...scope,
      action: { kind: "locateTurn", seq: 10 },
    }),
  );
  openTurn({ ...scope, revision: 12 });
  flush();
  await screen.findByText("Right history");
  release({ kind: "located", chatId: base });
  await late;
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  expect(screen.queryByText("Left history")).toBeNull();
  expect(screen.queryByDisplayValue("local draft")).toBeNull();
  await select(1);
  expect(screen.getByDisplayValue("local draft")).toBeTruthy();
});

it("keeps an archived unsent draft copyable behind a disclosure without sending or moving it", async () => {
  let moved = false;
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (action.kind === "handoffChat") {
      moved = true;
      return { kind: "located", chatId: side };
    }
    const value = read(chatId ?? base);
    if (moved && value.snapshot.chats) {
      value.snapshot.chats.home = side;
      value.snapshot.chats.items[0].archived = true;
      value.snapshot.chats.items[0].target = side;
      value.snapshot.readOnly = chatId === base;
    }
    return value;
  });
  mount();
  await screen.findByText("Left history");
  type("copy this later");
  await menu();
  fireEvent.click(await screen.findByText("Hand off and archive…"));
  fireEvent.click(await screen.findByText("Move to Chat 2"));
  await screen.findByText("Right history");
  expect(screen.queryByDisplayValue("copy this later")).toBeNull();
  await select(1);
  const summary = (await screen.findByText(/Unsent draft/)).closest("summary");
  if (!summary) throw new Error("Missing draft disclosure");
  expect(summary.parentElement?.hasAttribute("open")).toBe(false);
  fireEvent.click(summary);
  expect(summary.parentElement?.hasAttribute("open")).toBe(true);
  expect(await screen.findByText("copy this later")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Open continuing chat" }));
  await screen.findByText("Right history");
  expect(
    api.request.mock.calls.some(([r]) => r.action.kind === "sendMessage"),
  ).toBe(false);
});

it("keeps both live Stop targets and cancels only the selected queue entry", async () => {
  const current = read(side);
  const lists = chats(side);
  lists.stopGeneration = 2;
  lists.items[1] = {
    ...lists.items[1],
    state: "running",
    running: [`${side}.two`, "one"],
    pending: ["third", "fourth"],
    queued: 2,
  };
  current.snapshot.chats = lists;
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) => {
    if (chatId !== side) return read(base);
    if (action.kind === "stop")
      return { kind: "changed", change: current.snapshot.change };
    return current;
  });
  render(() => <CoordinatorChat spaceId="switch" activationEpoch={4} />);
  // Wait for Home, then open the busy destination.
  await screen.findByText("Left history");
  await select(2);
  await menu();
  expect(screen.getByText("Stop reply from Chat 1")).toBeTruthy();
  expect(screen.getByText("Stop reply from Chat 2")).toBeTruthy();
  fireEvent.click(screen.getByText("Cancel queued message 2"));
  await waitFor(() =>
    expect(api.request).toHaveBeenCalledWith(
      expect.objectContaining({
        chatId: side,
        action: { kind: "stop", generation: 2, turn: "fourth" },
      }),
    ),
  );
});

it("keeps one Continue per unresolved turn across a page boundary and a newer reply", async () => {
  const data = read(base);
  const list = chats(base);
  data.snapshot.chats = list;
  list.interruptions = [
    ["old", 6, "effect_uncertain"],
    ["t", 9, "effect_uncertain"],
  ];
  data.snapshot.change.revision = 12;
  data.snapshot.page = {
    nextBefore: 8,
    records: [
      {
        ...record(9, ""),
        item: { kind: "turn", state: "uncertain", reason: "effect_uncertain" },
      },
      {
        ...record(12, ""),
        turn: "done",
        item: { kind: "turn", state: "completed", reason: null },
      },
    ],
  };
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "continueReply") {
      await pending;
      return { kind: "changed", change: data.snapshot.change };
    }
    return data;
  });
  mount();
  await waitFor(() => expect(screen.getAllByText("Continue")).toHaveLength(2));
  expect(screen.getAllByText(/Commands may already have run/)).toHaveLength(2);
  const button = screen
    .getByText(/Interrupted reply #6/)
    .parentElement?.querySelector("button");
  if (!button) throw Error("Missing action for the earlier reply");
  fireEvent.click(button);
  fireEvent.click(button);
  expect(
    api.request.mock.calls
      .map(([r]) => r.action)
      .filter((a) => a.kind === "continueReply"),
  ).toEqual([{ kind: "continueReply", generation: 2, turn: "old" }]);
  finish();
});

it("retires an uncertain history action when the host reports no remaining cuts", async () => {
  const data = read(base);
  data.snapshot.chats = { ...chats(base), interruptions: [] };
  data.snapshot.page.records.push({
    ...record(2, ""),
    item: { kind: "turn", state: "uncertain", reason: "manual" },
  });
  api.request.mockResolvedValue(data);
  mount();
  await screen.findByText("Left history");
  expect(screen.queryByText("Continue")).toBeNull();
});

it("withholds automatic reads until the selected reply loads, even after a failed lookup", async () => {
  let fail!: () => void;
  const held = new Promise<never>((_, reject) => {
    fail = () => reject(Error());
  });
  api.request.mockImplementation(async ({ chatId, action }: ChatRequest) =>
    action.kind === "locateTurn" ? held : read(chatId ?? base),
  );
  openTurn({ spaceId: "switch", activationEpoch: 4, revision: 12 });
  mount();
  await screen.findByText("Left history");
  expect(visibleChat()?.locating).toBe(true);
  fail();
  fireEvent.click(await screen.findByText("Stay here"));
  await waitFor(() => expect(visibleChat()?.id).toBe(base));
  expect(visibleChat()?.locating).toBeFalsy();
});

it("permits an explicit end with a missing launcher only after queue cancellation", async () => {
  let data = read(base);
  const list = chats(base);
  list.interruptions = [["cut", 18, "effect_uncertain"]];
  list.stopGeneration = 2;
  list.endGeneration = 2;
  list.items[0].pending = ["queued"];
  list.items[0].queued = 1;
  data.snapshot.chats = list;
  data.snapshot.available = false;
  data.access.ready = false;
  data.access.agents = data.access.agents.map((agent) => ({
    ...agent,
    available: agent.id === "claude",
    reason: agent.id === "claude" ? null : "launcherUnavailable",
  }));
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "listModels")
      return {
        kind: "models",
        engine: action.engine,
        remembered: null,
        reason: null,
        models: [],
      };
    if (action.kind === "setChoice")
      return {
        kind: "preview",
        cursor: 20,
        model: null,
        review: "approved",
        full: "private",
        without_notes: "history",
        empty: "notes",
        empty_without_memory: "",
      };
    if (action.kind === "sendMessage")
      return { kind: "accepted", turn: "new", request: action.request };
    if (action.kind === "endReply" || action.kind === "confirmEngine") {
      const switched = action.kind === "confirmEngine";
      data = {
        ...data,
        access: {
          ...data.access,
          active: { agentId: switched ? "claude" : "codex", modelId: null },
          ready: switched,
        },
        snapshot: {
          ...data.snapshot,
          chats: chats(base),
          change: {
            activationEpoch: 4,
            revision: switched ? 21 : 20,
            generation: switched ? 3 : 2,
          },
          available: switched,
          engine: switched ? "claude" : "codex",
        },
      };
      return { kind: "changed", change: data.snapshot.change };
    }
    if (action.kind === "stop") {
      data = {
        ...data,
        snapshot: {
          ...data.snapshot,
          chats: { ...list, items: chats(base).items },
        },
      };
      return { kind: "changed", change: data.snapshot.change };
    }
    return data;
  });
  mount();
  fireEvent.click(await screen.findByText("End reply #18…"));
  await screen.findByText(/Their text stays in history/);
  expect(screen.queryByText("End without retrying")).toBeNull();
  expect(screen.queryByText("Continue")).toBeNull();
  await menu();
  fireEvent.click(await screen.findByText("Cancel queued message 1"));
  fireEvent.click(await screen.findByText("End without retrying"));
  expect(
    api.request.mock.calls
      .map(([r]) => r.action)
      .filter((a) =>
        ["stop", "endReply", "continueReply", "sendMessage"].includes(a.kind),
      ),
  ).toEqual([
    { kind: "stop", turn: "queued", generation: 2 },
    { kind: "endReply", turn: "cut", seq: 18, generation: 2 },
  ]);
  await waitFor(() => expect(screen.queryByText("End reply #18…")).toBeNull());
  fireEvent.keyDown(document, { key: "Escape" });
  fireEvent.click(screen.getByText("Codex · CLI default"));
  fireEvent.click(
    await screen.findByRole("button", { name: /^Agent Claude Code/ }),
  );
  fireEvent.click(await screen.findByText("Review context"));
  fireEvent.click(await screen.findByText("Show context"));
  await screen.findByText("private");
  fireEvent.click(await screen.findByLabelText("Start without prior context"));
  await screen.findByText("notes");
  fireEvent.click(screen.getByLabelText("Include memory"));
  await screen.findByText("No previous context.");
  fireEvent.click(screen.getByText("Confirm switch"));
  await screen.findByText("Claude Code · CLI default");
  type("new message only");
  fireEvent.click(screen.getByRole("button", { name: "Send" }));
  await waitFor(() =>
    expect(
      api.request.mock.calls
        .map(([r]) => r.action)
        .filter((a) => a.kind === "confirmEngine" || a.kind === "sendMessage"),
    ).toEqual([
      {
        kind: "confirmEngine",
        engine: "claude",
        generation: 2,
        review: "approved",
        sharing: "emptyWithoutMemory",
      },
      expect.objectContaining({
        kind: "sendMessage",
        generation: 3,
        text: "new message only",
      }),
    ]),
  );
});
it.each(["manage", "send", "stop"] as const)(
  "requires %s permission to end a reply",
  async (right) => {
    const data = read(base);
    data.snapshot.chats = {
      ...chats(base),
      interruptions: [["cut", 18, "manual"]],
      stopGeneration: 2,
      endGeneration: 2,
    };
    data.access.rights = { ...data.access.rights, [right]: false };
    api.request.mockResolvedValue(data);
    mount();
    await screen.findByText("Left history");
    expect(screen.queryByText(/End reply/)).toBeNull();
  },
);

it("retires a timed-out destination only on its own mount and lets a new click win", async () => {
  const now = vi.spyOn(Date, "now").mockReturnValue(1000);
  try {
    openTurn({ spaceId: "switch", activationEpoch: 4, revision: 9 });
    now.mockReturnValue(12000);
    const earlier = read(base);
    earlier.snapshot.change.activationEpoch = 3;
    api.request.mockResolvedValueOnce(earlier);
    const old = render(() => (
      <CoordinatorChat spaceId="switch" activationEpoch={3} />
    ));
    await screen.findByText("Left history");
    expect(pendingTurn()?.activationEpoch).toBe(4);
    old.unmount();
    const current = mount();
    await screen.findByText("Left history");
    expect(pendingTurn()).toBeUndefined();
    expect(visibleChat()?.locating).toBeFalsy();
    expect(
      api.request.mock.calls.some(([r]) => r.action.kind === "locateTurn"),
    ).toBe(false);
    current.unmount();
    openTurn({ spaceId: "switch", activationEpoch: 4, revision: 10 });
    now.mockReturnValue(23000);
    openTurn({ spaceId: "switch", activationEpoch: 4, revision: 17 });
    mount();
    await screen.findByText("Right history");
    expect(visibleChat()?.id).toBe(side);
    expect(
      api.request.mock.calls
        .map(([r]) => r.action)
        .filter((a) => a.kind === "locateTurn"),
    ).toEqual([{ kind: "locateTurn", seq: 17 }]);
  } finally {
    now.mockRestore();
  }
});

it("puts labeled New chat in the title, marks the current chat and Home, and separates handoff", async () => {
  mount();
  await screen.findByText("Left history");
  await menu();
  const dialog = await screen.findByRole("dialog", { name: "Conversations" });
  const header = dialog.querySelector("[data-conversations-header]");
  const plus = screen.getByRole("button", { name: "New chat" });
  expect(header?.contains(plus)).toBe(true);
  expect(plus.getAttribute("title")).toBe("New chat");
  const list = dialog.querySelector("[data-conversations-list]");
  const row = list?.querySelector<HTMLButtonElement>(
    'button[aria-current="true"]',
  );
  expect(row?.getAttribute("aria-current")).toBe("true");
  expect(row?.querySelector("svg")).toBeTruthy();
  expect(row?.textContent).toContain("Chat 1");
  expect(row?.textContent).toContain("Home");
  const handoff = screen.getByText("Hand off and archive…").closest("button");
  expect(list?.contains(handoff)).toBe(false);
  expect(handoff?.closest("[data-conversations-handoff]")).toBeTruthy();
  if (!handoff) throw new Error("missing handoff button");
  // Opening handoff changes nothing until an active destination is chosen.
  fireEvent.click(handoff);
  expect(await screen.findByText("Move to Chat 2")).toBeTruthy();
  const handoffSection = document.querySelector("[data-conversations-handoff]");
  const cancel = handoffSection?.querySelector("button");
  expect(cancel?.textContent).toBe("Cancel");
  expect(
    api.request.mock.calls.some(([r]) => r.action.kind === "handoffChat"),
  ).toBe(false);
  if (!cancel) throw new Error("missing cancel button");
  fireEvent.click(cancel);
  await screen.findByText("Chat 1");
  expect(screen.queryByText("Move to Chat 2")).toBeNull();
});
