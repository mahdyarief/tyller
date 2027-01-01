// @vitest-environment jsdom

import type { ChatRequest } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ApprovalBar from "../ApprovalBar";
import { CoordinatorChat } from "../CoordinatorChat";
import CoordinatorPage from "../CoordinatorPage";
import { record, reply } from "../coordinator-chat/fixtures";
import { OpenCoordinator } from "../coordinatorTab";
import type { WorkerSession } from "../WorkerPanel";
import { coordinatorReply, pendingReply, viewOnlyReply } from "./fixtures/coordinator";

const api = vi.hoisted(() => ({ workspace: vi.fn(), request: vi.fn(), topic: vi.fn() }));
vi.mock("@/core/bindings", () => ({
  commands: { coordinatorChat: api.request },
}));
vi.mock("@/core/commands", () => ({ commands: { workspaceCommand: api.workspace } }));
vi.mock("@/core/state", () => ({
  useTopic: api.topic,
  useStateStreamToken: () => token,
}));
const [token, connect] = createSignal<string | undefined>("open");
const [revision, publish] = createSignal(1);
const mount = () =>
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
beforeEach(() => {
  connect("open");
  publish(1);
  api.topic.mockImplementation((name: string) => name.startsWith("chat:") ? ({
    get value() {
      return { activationEpoch: 4, generation: 2, revision: revision() };
    },
  }) : {});
  api.request.mockResolvedValue(reply());
});
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("pages backward and replaces partial text without moving composer focus", async () => {
  api.request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "page"
      ? {
          kind: "page",
          page: { records: [record(1, "first ")], nextBefore: null },
        }
      : reply({
          change: { activationEpoch: 4, generation: 2, revision: revision() },
          page: {
            records: [
              record(
                2,
                revision() === 1 ? "partial" : "complete",
                revision() === 1,
              ),
            ],
            nextBefore: 2,
          },
        }),
  );
  mount();
  await screen.findByText("partial");
  expect(api.topic).toHaveBeenCalledWith("chat:a");
  fireEvent.click(screen.getByText("Load earlier messages"));
  await screen.findByText("first partial");
  expect(api.request).toHaveBeenCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "page", before: 2 },
  });
  const input = screen.getByRole("textbox");
  expect(document.activeElement).toBe(input);
  publish(9);
  flush();
  await screen.findByText("first complete");
  expect(document.activeElement).toBe(input);
  expect(screen.getByRole("log").textContent).toMatch(/first.*complete/);
  expect(screen.queryByText("partial")).toBeNull();
  expect(screen.queryByText("Load earlier messages")).toBeNull();
});

it("prevents duplicate sends and retries ambiguous delivery only on demand with the original key", async () => {
  let reject!: () => void;
  const sent: ChatRequest["action"][] = [];
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage") return reply();
    sent.push(action);
    if (sent.length === 1)
      return new Promise((_, fail) => {
        reject = fail;
      });
    return { kind: "accepted", turn: "t", request: action.request };
  });
  mount();
  const box = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
  fireEvent.input(box, { target: { value: "a message" } });
  flush();
  const button = screen.getByText("Send");
  fireEvent.click(button);
  fireEvent.click(button);
  expect(sent).toHaveLength(1);
  reject();
  fireEvent.click(await screen.findByText("Retry message"));
  await waitFor(() => expect(box.value).toBe(""));
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
  expect(sent[0]).toEqual({
    kind: "sendMessage",
    generation: 2,
    request: expect.stringMatching(/^[0-9a-f]{32}$/),
    text: "a message",
  });
});

it("ignores a late snapshot after a Space change", async () => {
  let finish!: (value: unknown) => void;
  api.request.mockImplementation(({ spaceId }: ChatRequest) =>
    spaceId === "a"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : Promise.resolve(reply()),
  );
  const [space, setSpace] = createSignal("a");
  render(() => <CoordinatorChat spaceId={space()} activationEpoch={4} />);
  flush();
  setSpace("b");
  flush();
  await screen.findByText("Hello");
  finish(
    reply({ page: { records: [record(2, "wrong Space")], nextBefore: null } }),
  );
  await Promise.resolve();
  flush();
  expect(screen.queryByText("wrong Space")).toBeNull();
  expect(screen.getByText("Hello")).toBeTruthy();
});

it("preserves history and warns on corruption, low storage and interrupted turns", async () => {
  api.request.mockResolvedValue(
    reply({
      readOnly: true,
      storageWarning: true,
      state: "uncertain",
      activeTurn: "t",
    }),
  );
  mount();
  await screen.findByText("Hello");
  for (const text of [/read-only/, /nearly full/, /Interrupted/])
    expect(screen.getByText(text)).toBeTruthy();
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.queryByText("Stop reply")).toBeNull();
});

it("keeps history without Codex and offers only bot settings", async () => {
  api.request.mockResolvedValue(reply({ available: false }));
  const session = {
    props: { spaceId: "a", activationEpoch: 4 },
    catalog: () => ({ canStart: true }),
    busy: () => false,
    config: () => undefined,
    runs: () => [],
  } as unknown as WorkerSession;
  render(() => (
    <CoordinatorPage chat session={session} />
  ));
  await screen.findByText("Hello");
  expect(screen.getByText(/Codex is unavailable/)).toBeTruthy();
  expect(screen.getByText(/Install or sign in to Codex/)).toBeTruthy();
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.queryByText("Terminal mode")).toBeNull();
  fireEvent.click(screen.getByLabelText("Chat settings"));
  await screen.findByText("Memory");
  expect(screen.queryByText("Terminal mode")).toBeNull();
});

it("accepts a stop receipt and refreshes the active turn", async () => {
  let stopped = false;
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "stop") {
      stopped = true;
      return {
        kind: "changed",
        change: { activationEpoch: 4, generation: 2, revision: 2 },
      };
    }
    return reply({
      activeTurn: stopped ? null : "t",
      state: stopped ? "cancelled" : "running",
    });
  });
  mount();
  fireEvent.click(await screen.findByText("Stop reply"));
  await screen.findByText("Cancelled");
  expect(screen.queryByText("Stop reply")).toBeNull();
});

it("counts UTF-8 bytes before sending", async () => {
  mount();
  const box = await screen.findByRole("textbox");
  fireEvent.input(box, { target: { value: "é".repeat(16385) } });
  flush();
  expect(screen.getByText("Send").closest("button")?.disabled).toBe(true);
  expect(screen.getByText(/32 KiB/)).toBeTruthy();
});

it("keeps split fragments of only the newest cumulative answer", async () => {
  const part = (seq: number, text: string, batch: number) => ({
    ...record(seq, text),
    item: {
      kind: "assistant" as const,
      text,
      batch,
      partial: true,
      truncated: false,
    },
  });
  api.request.mockResolvedValue(
    reply({
      page: {
        records: [
          part(2, "discarded", 2),
          part(3, "first part ", 3),
          part(4, "second part", 3),
        ],
        nextBefore: null,
      },
    }),
  );
  mount();
  await screen.findByText("first part second part");
  expect(screen.queryByText("discarded")).toBeNull();
});

it("requests a host-chosen archive without sending a path", async () => {
  api.request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "archive"
      ? { kind: "archived", path: "private-copy" }
      : reply({ storageWarning: true }),
  );
  mount();
  fireEvent.click(await screen.findByText("Archive a local copy"));
  await screen.findByText(/private-copy/);
  expect(
    api.request.mock.calls.find(([v]) => v.action.kind === "archive")?.[0]
      .action,
  ).toEqual({ kind: "archive" });
});

it("links offline reports to the current task and worker without starting a turn", async () => {
  const focus = vi.fn();
  const open = vi.fn();
  const session = {
    props: { openChatTask: open },
    catalog: () => ({tasks: [{id: 3}]}),
    runs: () => [{runId: "ours", tabId: 81}],
    focus,
  } as unknown as WorkerSession;
  api.request.mockResolvedValue(reply({
    available: false,
    page: {
      nextBefore: null,
      records: ["ours", "unknown"].map((run, i) => ({
        ...record(i+1, ""),
        turn: null,
        item: {kind: "worker" as const, run, task: i ? "42" : "3", summary: `Report ${run}`},
      })),
    },
  }));
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} session={session} />);
  await screen.findByText("Report ours");
  fireEvent.click(screen.getByText("Open task"));
  fireEvent.click(screen.getByRole("button", { name: /^More:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Open tab" }));
  expect(open).toHaveBeenCalledWith(3);
  expect(focus).toHaveBeenCalledWith(81);
  expect(screen.getAllByText("Open task")).toHaveLength(1);
  expect(api.request.mock.calls.every(([r]) => r.action.kind === "snapshot")).toBe(true);
});

it("opens empty history without inactive chat controls or launching a terminal", async () => {
  api.request.mockResolvedValue({
    ...reply({ available: false, page: { records: [], nextBefore: null } }),
    engines: [],
    policy_access: true,
    wake: { enabled: false, canManage: true },
  });
  mount();
  await screen.findByText(/Codex is unavailable/);
  expect(screen.queryByText(/What should we work on/)).toBeNull();
  expect(screen.queryByText("Send")).toBeNull();
  expect(screen.queryByLabelText("Direct actions")).toBeNull();
  expect(api.request.mock.calls.every(([request]) => request.action.kind === "snapshot")).toBe(true);
});

it("shows the CLI fallback and only offers engines the host can run", async () => {
  api.request.mockResolvedValue({
    ...reply({ engine: "claude", cliOnly: true }),
    engines: ["claude"],
  });
  mount();
  await screen.findByText(/CLI restrictions only/);
  expect(screen.queryByText(/Switch to Codex/)).toBeNull();
  expect(screen.getByRole("textbox")).toBeTruthy();
});

it("offers a remedy when the launcher is unavailable", async () => {
  api.request.mockResolvedValue(reply({ engine: "claude", available: false }));
  mount();
  await screen.findByText(/Install or sign in to Claude Code/);
  expect(screen.queryByText(/CLI restrictions only/)).toBeNull();
  expect(screen.queryByRole("textbox")).toBeNull();
});

it("shows the Codex fallback and the available Claude switch", async () => {
  api.request.mockResolvedValue({
    ...reply({ engine: "codex", cliOnly: true }),
    access: coordinatorReply({ agents: pendingReply.access.agents }).access,
  });
  mount();
  await screen.findByText(/CLI restrictions only/);
  expect(screen.getByRole("button", { name: "Codex · CLI default" })).toBeTruthy();
  expect(screen.getByRole("textbox")).toBeTruthy();
});

it("changes worker approval from a dropdown like Access, by keyboard and with its note read out", async () => {
  api.request.mockResolvedValue(coordinatorReply({ delegation: "available" }));
  const changeApproval = vi.fn(async () => {});
  const session = {
    props: { spaceId: "a", activationEpoch: 0 }, changeApproval,
    catalog: () => ({ approval: "always", canSetApproval: true, canManage: true }), busy: () => false,
    config: () => undefined, runs: () => [],
  } as unknown as WorkerSession;
  render(() => <CoordinatorPage chat session={session} />);
  fireEvent.click(await screen.findByLabelText("Chat settings"));
  const approval = await screen.findByRole("button", { name: "Worker approval Always allow" });
  const access = screen.getByRole("button", { name: "Access Full access" });
  expect(approval.className).toBe(access.className);
  expect(approval.getAttribute("aria-haspopup")).toBe("listbox");
  const note = document.getElementById(approval.getAttribute("aria-describedby")!);
  expect(note?.textContent).toBe("No prompt. Up to 4 workers at your cost.");
  fireEvent.keyDown(approval, { key: "Enter" });
  fireEvent.keyDown(await screen.findByRole("option", { name: "Ask first" }), { key: "Enter" });
  await waitFor(() => expect(changeApproval).toHaveBeenCalledExactlyOnceWith("ask"));
  expect(screen.getByRole("dialog", { name: "Conversation settings" })).toBeTruthy();
});

it("opens a floating menu and isolates advanced counters in a dialog", async () => {
  api.request.mockResolvedValue({
    ...reply(), policy_access: true,
    wake: { enabled: false, hourly: 2, daily: 4, hourUsed: 0, dayUsed: 0 },
  });
  const session = {
    props: { spaceId: "a", activationEpoch: 4 },
    catalog: () => ({ approval: "ask" }), busy: () => false,
    config: () => undefined, runs: () => [],
  } as unknown as WorkerSession;
  render(() => <CoordinatorPage chat session={session} />);
  await screen.findByRole("textbox");
  fireEvent.click(screen.getByLabelText("Chat settings"));
  await screen.findByText("Worker approval");
  expect(screen.queryByText(/Automatic turns off|Close settings|Terminal mode/)).toBeNull();
  fireEvent.click(screen.getByText("Advanced…"));
  await screen.findByText(/Automatic turns off/);
  expect(screen.getByText("Direct action permissions")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByText("Direct action permissions")).toBeNull());
});

it.each([
  ["queued", "Queued"], ["running", "Working…"], ["completed", ""], ["failed", "Sign in"],
] as const)("groups %s and effects under one status", async (state, label) => {
  api.request.mockResolvedValue(reply({ state, page: { nextBefore: null, records: [
    { ...record(1, ""), item: { kind: "turn", state: "accepted", reason: null } },
    { ...record(2, ""), item: { kind: "effectStarted", operation: "codex_turn" } },
    { ...record(3, ""), item: { kind: "turn", state, reason: state === "failed" ? "login_required" : null } },
  ] } }));
  mount();
  await screen.findByRole("article");
  expect(screen.getAllByRole("article")).toHaveLength(1);
  if (label) expect(screen.getByText(new RegExp(label))).toBeTruthy();
  expect(screen.queryByText("Done")).toBeNull();
  expect(screen.queryByText(/Started · codex_turn/)).toBeNull();
  expect(screen.queryByText(/^\d+ steps?$/)).toBeNull();
  expect(screen.queryByText("Technical details") !== null).toBe(state === "failed");
});

function acceptNextMessage() {
  api.request.mockImplementationOnce(async ({ action }: ChatRequest) => {
    if (action.kind !== "sendMessage") throw Error("Expected sendMessage");
    return { kind: "accepted", turn: "queued", request: action.request };
  });
}

it("fills a focused draft and protects IME, Shift+Enter and phone newlines", async () => {
  api.request.mockResolvedValue(
    reply({ page: { records: [], nextBefore: null } }),
  );
  mount();
  const box = (await screen.findByRole("textbox")) as HTMLTextAreaElement;
  fireEvent.click(screen.getByText("Summarize recent changes"));
  flush();
  expect(box.value).toBe("Summarize recent changes");
  expect(document.activeElement === box).toBe(true);
  fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
  fireEvent.keyDown(box, { key: "Enter", isComposing: true });
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  fireEvent.keyDown(box, { key: "Enter" });
  vi.unstubAllGlobals();
  expect(
    api.request.mock.calls.every(([r]) => r.action.kind === "snapshot"),
  ).toBe(true);
  acceptNextMessage();
  fireEvent.keyDown(box, { key: "Enter" });
  expect(api.request.mock.calls.at(-1)?.[0].action.kind).toBe("sendMessage");
  await waitFor(() => expect(box.value).toBe(""));
});

it("queues a draft separately from stopping the current reply", async () => {
  api.request.mockResolvedValue(reply({ activeTurn: "t", state: "running" }));
  mount();
  const box = await screen.findByRole<HTMLTextAreaElement>("textbox");
  expect(screen.queryByText("Send")).toBeNull();
  fireEvent.input(box, { target: { value: "Next" } });
  flush();
  expect(screen.getByText("Stop reply")).toBeTruthy();
  acceptNextMessage();
  fireEvent.click(screen.getByText("Queue message"));
  expect(api.request.mock.calls.at(-1)?.[0].action).toMatchObject({
    kind: "sendMessage",
    text: "Next",
  });
  await waitFor(() => expect(box.value).toBe(""));
});

it("requires explicit Manage consent on an unconfigured Space", async () => {
  api.request.mockResolvedValue(coordinatorReply());
  render(() => <CoordinatorChat spaceId="a" activationEpoch={0} />);
  fireEvent.click(await screen.findByLabelText("Chat settings"));
  fireEvent.click(await screen.findByRole("button", { name: "Set up worker approval" }));
  const allow = await screen.findByText("Allow workers");
  expect(api.workspace).not.toHaveBeenCalled();
  fireEvent.click(allow);
  fireEvent.click(allow);
  await waitFor(() => expect(api.workspace).toHaveBeenCalledExactlyOnceWith({
    kind: "setOrchestration", spaceId: "a", enabled: true, activationEpoch: 0, expectedRevision: 0,
  }));
});

it("keeps history for View without offering send or worker consent", async () => {
  api.request.mockResolvedValue({ ...reply(), access: viewOnlyReply.access });
  mount();
  await screen.findByText("Hello");
  expect(screen.getByText(/Ask the Space owner/)).toBeTruthy();
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.queryByText("Allow workers")).toBeNull();
});

it("shows a pending action without expanding settings and drops it on decision", async () => {
  api.request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "policy" ? { kind: "policy", rows: action.edit.kind === "list"
      ? [{ id: "p", pending: true, detail: "Read report", remaining: 60 }] : [] }
      : { ...reply({ state: "awaitingApproval", activeTurn: "t" }), policy_access: true });
  mount();
  await screen.findByText("Read report");
  expect(screen.queryByText("Direct action permissions")).toBeNull();
  fireEvent.click(screen.getByText("Allow once"));
  await waitFor(() => expect(screen.queryByText("Read report")).toBeNull());
  expect(api.request).toHaveBeenCalledWith(expect.objectContaining({
    action: { kind: "policy", generation: 2, edit: { kind: "decide", id: "p", choice: "once" } },
  }));
});

it("moves the same worker approval between chat and fallback", async () => {
  const [focused, focus] = createSignal(1);
  const session = { key: JSON.stringify(["boot", "a", 4]), props: { name: "Atlas" } } as WorkerSession;
  const send = vi.fn(async () => ({ runs: [], proposals: [
    { id: "p", member: { provider: "codex", tabName: "csv", title: "Fix CSV", brief: "Only src" } },
  ] }));
  const open = vi.fn(() => focus(2));
  render(() => <OpenCoordinator value={() => open}>
    <CoordinatorChat spaceId="a" activationEpoch={4} session={session} focused={focused()} />
    <ApprovalBar key={session.key} elsewhere={false} spaceId="a" name="Atlas" bootId="boot" activationEpoch={4} send={send} />
  </OpenCoordinator>);
  const button = await screen.findByText("Start worker");
  expect(button.closest('[aria-label="Space chat"]')).toBeTruthy();
  expect(screen.getAllByLabelText("Approval")).toHaveLength(1);
  expect(screen.getByText(/Requested scope/)).toBeTruthy();
  focus(0);
  flush();
  expect(await screen.findByText("Approve 1")).toBeTruthy();
  expect(screen.queryByText("Start worker")).toBeNull();
  fireEvent.click(screen.getByText("Review in Coordinator"));
  expect(open).toHaveBeenCalledOnce();
  expect(await screen.findByText("Start worker")).toBeTruthy();
  expect(send).toHaveBeenCalledOnce();
});

it("answers the current worker question with both revisions, then removes the card", async () => {
  const session = { key: JSON.stringify(["boot", "a", 4]), props: { name: "Atlas" } } as WorkerSession;
  const send = vi.fn().mockResolvedValueOnce({ runs: [{
    runId: "w", revision: 4, tabName: "Review", status: "question",
    canSend: true, questionRevision: 3, report: "Which files?", choices: ["Only tests"],
  }] }).mockResolvedValue({ runs: [] });
  render(() => <>
    <CoordinatorChat spaceId="a" activationEpoch={4} session={session} />
    <ApprovalBar spaceId="a" bootId="boot" activationEpoch={4} send={send} />
  </>);
  fireEvent.click(await screen.findByText("Only tests"));
  flush();
  fireEvent.click(screen.getByRole("button", { name: "Send answer" }));
  await waitFor(() => expect(screen.queryByText("Which files?")).toBeNull());
  expect(send).toHaveBeenLastCalledWith(expect.objectContaining({
    kind: "sendMessage", runId: "w", revision: 4, questionRevision: 3,
    message: "Only tests", requestId: expect.any(String),
  }));
});

it("counts what is open in the header in a fixed order, not in rows above the message box", async () => {
  const session = { props: { name: "Atlas" }, focus: vi.fn(), setConfirmStop: vi.fn(),
    catalog: () => ({ tasks: [{ id: 5, title: "Order", status: "waiting", revision: 1, links: ["https://github.com/o/r/pull/5"] }] }),
    runs: () => [{ runId: "a", child: true, status: "running", tabName: "a", revision: 1 }] } as unknown as WorkerSession;
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} session={session} />);
  const header = (await screen.findByRole("button", { name: "1 waiting task" })).closest("header")!;
  expect(header.textContent).toContain("Atlas");
  expect([...header.querySelectorAll("[aria-haspopup=dialog]")].map((e) => e.textContent).slice(0, 3))
    .toEqual(["1 waiting", "1 pull request", "1 worker"]);
});

it("holds Enter and Send until a new recipient is reviewed", async () => {
  api.request.mockResolvedValue(pendingReply);
  render(() => <CoordinatorChat spaceId="a" activationEpoch={0} />);
  const box = await screen.findByRole("textbox") as HTMLTextAreaElement;
  await screen.findByText("Next message · Claude Code · Sonnet");
  fireEvent.input(box, { target: { value: "Keep this draft" } });
  flush();
  fireEvent.keyDown(box, { key: "Enter" });
  expect(screen.getByText("Send").closest("button")?.disabled).toBe(true);
  expect(api.request.mock.calls.every(([r]) => r.action.kind === "snapshot")).toBe(true);
  expect(box.value).toBe("Keep this draft");
});

it("leaves the focus on an opened reply while updates arrive", async () => {
  const text = "Checking\n\nDone";
  const shape = { version: 1, total: 1, steps: [{ label: "Read", at: 10 }], answer: { start: 10, end: 14 } };
  const item = { kind: "assistant" as const, batch: 1, text, partial: false, truncated: false, shape };
  api.request.mockImplementation(async () => reply({
    change: { activationEpoch: 4, generation: 2, revision: revision() },
    page: { records: [{ ...record(1, ""), item }], nextBefore: null },
  }));
  mount();
  const summary = (await screen.findByText("1 step")).closest("summary");
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox")));
  summary?.focus();
  const calls = api.request.mock.calls.length;
  publish(2);
  await waitFor(() => expect(api.request.mock.calls.length).toBeGreaterThan(calls));
  await new Promise((done) => setTimeout(done, 20));
  expect(document.activeElement).toBe(summary);
});

it("marks the Coordinator frame while a phone keyboard shrinks the visual viewport", async () => {
  const listeners = new Map<string, Set<() => void>>();
  const viewport = {
    height: 350,
    offsetTop: 0,
    scale: 1,
    addEventListener(type: string, fn: () => void) {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(fn);
    },
    removeEventListener(type: string, fn: () => void) {
      listeners.get(type)?.delete(fn);
    },
  };
  const originalViewport = Object.getOwnPropertyDescriptor(
    window,
    "visualViewport",
  );
  const originalHeight = window.innerHeight;
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: viewport,
  });
  Object.defineProperty(window, "innerHeight", {
    configurable: true,
    value: 800,
  });
  const session = {
    props: { spaceId: "a", activationEpoch: 4 },
    catalog: () => ({ approval: "ask" }),
    busy: () => false,
    config: () => undefined,
    runs: () => [],
  } as unknown as WorkerSession;
  try {
    const view = render(() => <CoordinatorPage chat session={session} />);
    await screen.findByRole("textbox");
    const frame = view.container.querySelector<HTMLElement>(
      ".coordinator-frame",
    );
    expect(frame).toBeTruthy();
    expect(frame?.hasAttribute("data-keyboard")).toBe(true);
    expect(frame?.style.maxHeight).toBe("350px");
    viewport.height = 760;
    for (const listener of listeners.get("resize") ?? []) listener();
    expect(frame?.hasAttribute("data-keyboard")).toBe(false);
    expect(frame?.style.maxHeight).toBe("760px");
    view.unmount();
  } finally {
    if (originalViewport)
      Object.defineProperty(window, "visualViewport", originalViewport);
    else
      delete (window as unknown as { visualViewport?: unknown })
        .visualViewport;
    Object.defineProperty(window, "innerHeight", {
      configurable: true,
      value: originalHeight,
    });
  }
});
