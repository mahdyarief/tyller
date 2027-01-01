// @vitest-environment jsdom
import type { ChatRequest } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import * as web from "@solidjs/web";
import * as solid from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import type { WorkerSession } from "../WorkerPanel";
import { reply } from "./fixtures";

const api = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: api } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  localStorage.clear();
  sessionStorage.clear();
  api.mockReset();
});
const scope = { spaceId: "reload", activationEpoch: 4 };
const session = { scope, props: {} } as unknown as WorkerSession;
const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
const button = () =>
  screen.getByRole<HTMLButtonElement>("button", {
    name: /^(Send|Retry message|Retry comment)$/,
  });

// Drop all module-level draft caches. Keep only this document's Storage.
async function load(kind: "chat" | "comment", remote: boolean) {
  cleanup();
  vi.doMock("solid-js", () => solid);
  vi.doMock("@solidjs/web", () => web);
  vi.resetModules();
  if (remote) {
    const { setRemoteContext } = await import("@/core/remoteWorkspace");
    setRemoteContext({
      session: { id: "peer", label: "Web", headless: false },
      documentNonce: crypto.randomUUID(),
      grant: { input: true, app: true, tabs: true },
    });
  }
  if (kind === "chat") {
    const { CoordinatorChat } = await import("../CoordinatorChat");
    render(() => <CoordinatorChat {...scope} />);
  } else {
    const { default: TaskActivity } = await import("../TaskActivity");
    render(() => (
      <TaskActivity
        task={{
          id: 2,
          createdAt: 30,
          title: "Export",
          revision: 3,
          status: "waiting",
        }}
        session={session}
        focus={1}
        comment
      />
    ));
  }
  await screen.findByRole("textbox");
}

it.each([
  ["chat", false],
  ["comment", false],
  ["chat", true],
  ["comment", true],
] as const)(
  "retries one %s after a lost receipt and a document reload (remote=%s)",
  async (kind, remote) => {
    const sent: ChatRequest[] = [];
    const receipts = new Set<string>();
    api.mockImplementation(async (input: ChatRequest) => {
      const a = input.action;
      if (a.kind === "taskActivity")
        return {
          kind: "activity",
          activity: { task: a.task, entries: [], earlier: false },
        };
      if (a.kind !== "commentTask" && a.kind !== "sendMessage") return reply();
      sent.push(input);
      const request =
        a.kind === "commentTask" ? `comment/${a.task}/${a.request}` : a.request;
      receipts.add(request);
      if (sent.length === 1) throw Error("lost receipt");
      return { kind: "accepted", request, turn: "one" };
    });
    await load(kind, remote);
    fireEvent.input(field(), { target: { value: "Keep one copy" } });
    solid.flush();
    await waitFor(() => expect(button().disabled).toBe(false));
    fireEvent.click(button());
    await screen.findByText(/Delivery uncertain/);
    expect((remote ? localStorage : sessionStorage).length).toBe(0);
    await load(kind, remote);
    expect(sent).toHaveLength(1);
    expect(field().value).toBe("Keep one copy");
    await waitFor(() => expect(button().disabled).toBe(false));
    fireEvent.click(button());
    await waitFor(() => expect(field().value).toBe(""));
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
    expect(receipts.size).toBe(1);
    await load(kind, remote);
    expect(field().value).toBe("");
    expect(sent).toHaveLength(2);
  },
);

it.each(["chat", "comment"] as const)(
  "records the %s ID before the reply, including an unrelated receipt",
  async (kind) => {
    const actions: ChatRequest["action"][] = [];
    let acknowledge!: (reply: unknown) => void;
    api.mockImplementation(async ({ action }: ChatRequest) => {
      if (action.kind === "taskActivity")
        return {
          kind: "activity",
          activity: { task: 2, entries: [], earlier: false },
        };
      if (action.kind !== "commentTask" && action.kind !== "sendMessage")
        return reply();
      actions.push(action);
      if (actions.length === 1)
        return new Promise((resolve) => {
          acknowledge = resolve;
        });
      return { kind: "accepted", turn: "wrong", request: "unrelated" };
    });
    await load(kind, false);
    fireEvent.input(field(), { target: { value: "In flight" } });
    solid.flush();
    await waitFor(() => expect(button().disabled).toBe(false));
    fireEvent.click(button());
    await waitFor(() => expect(actions).toHaveLength(1));
    await load(kind, false);
    await screen.findByText(/Delivery uncertain/);
    expect(actions).toHaveLength(1);
    await waitFor(() => expect(button().disabled).toBe(false));
    fireEvent.click(button());
    await waitFor(() => expect(actions).toHaveLength(2));
    expect(actions[0]).toEqual(actions[1]);
    acknowledge({ kind: "accepted", turn: "wrong", request: "different" });
    await load(kind, false);
    expect(field().value).toBe("In flight");
    expect(actions).toHaveLength(2);
  },
);

it.each(["chat", "comment"] as const)(
  "holds an incomplete %s after reload without serializing image data",
  async (kind) => {
    const { composerDraft } = await import("./draft");
    const about = kind === "comment" ? "comment/2@30" : undefined;
    const draft = composerDraft(scope.spaceId, 4, false, () => 1, about);
    draft.edit("Photo [Image #1]");
    draft.submitted({
      text: "Photo [Image #1]",
      images: ["private-handle"],
      request: draft.request(),
      generation: 2,
    });
    expect(JSON.stringify(localStorage)).not.toMatch(/private-handle|Image #1/);
    api.mockImplementation(async ({ action }: ChatRequest) =>
      action.kind === "taskActivity"
        ? {
            kind: "activity",
            activity: { task: 2, entries: [], earlier: false },
          }
        : reply(),
    );
    await load(kind, false);
    await screen.findByText(/original context is unavailable/);
    expect(field().value).toBe("Photo");
    expect(field().readOnly).toBe(true);
    expect(button().disabled).toBe(true);
    fireEvent.keyDown(field(), { key: "Enter" });
    solid.flush();
    expect(
      api.mock.calls.every(([r]) =>
        ["snapshot", "taskActivity"].includes(r.action.kind),
      ),
    ).toBe(true);
    fireEvent.click(screen.getByText("Discard draft"));
    solid.flush();
    expect(field().value).toBe("");
    expect(localStorage.length).toBe(0);
  },
);

it("preserves safe legacy words, scopes pending IDs and protects identical edits in another document", async () => {
  const name = 'tyller.coordinator.draft:["reload",4,"comment/2"]';
  localStorage.setItem(name, "plain");
  const { composerDraft } = await import("./draft");
  const open = (id = "reload", epoch = 4, about = "comment/2@30") =>
    composerDraft(id, epoch, false, undefined, about);
  const old = open();
  expect(old.draft()).toBe("plain");
  const request = old.request();
  old.submitted({ text: "plain", request, generation: 2 });
  expect(open("other").draft()).toBe("");
  expect(open("reload", 5).draft()).toBe("");
  expect(open("reload", 4, "comment/3@30").draft()).toBe("");
  expect(open("reload", 4, "comment/2@99").request()).not.toBe(request);
  vi.resetModules();
  const { composerDraft: next } = await import("./draft");
  const later = next("reload", 4, false, undefined, "comment/2@30");
  expect(later.request()).toBe(request);
  later.edit("changed");
  later.edit("plain");
  old.accepted();
  expect(localStorage.getItem(name)).toBe("plain");
  expect(later.request()).not.toBe(request);
  expect(open().request()).not.toBe(request);
});

it("does not persist a secret, a quoted reply or its target as retry content", async () => {
  const { composerDraft } = await import("./draft");
  const draft = composerDraft("private", 4, false);
  draft.edit("token=fixture");
  draft.submitted({
    request: draft.request(),
    text: "token=fixture",
    generation: 2,
  });
  expect(localStorage.length).toBe(0);
  draft.edit("thanks");
  draft.submitted({
    request: `reply/private-turn/2/${draft.request()}`,
    text: "private quote\nthanks",
    generation: 2,
  });
  expect(JSON.stringify(localStorage)).not.toMatch(
    /private-turn|private quote|token=fixture/,
  );
  vi.resetModules();
  const fresh = (await import("./draft")).composerDraft("private", 4, false);
  expect(fresh.draft()).toBe("thanks");
  expect(fresh.recovery?.incomplete).toBe(true);
});

it.each(["chat", "comment"] as const)(
  "refuses a stale %s rather than replacing the ID",
  async (kind) => {
    const { composerDraft } = await import("./draft");
    const draft = composerDraft(
      "reload",
      4,
      false,
      undefined,
      kind === "comment" ? "comment/2@30" : undefined,
    );
    draft.edit("Previous");
    draft.submitted({
      request: draft.request(),
      text: "Previous",
      generation: 1,
    });
    api.mockImplementation(async ({ action }: ChatRequest) =>
      action.kind === "taskActivity"
        ? {
            kind: "activity",
            activity: { task: 2, entries: [], earlier: false },
          }
        : reply(),
    );
    await load(kind, false);
    await screen.findByText(/original context is unavailable/);
    expect(field().value).toBe("Previous");
    expect(button().disabled).toBe(true);
    expect(
      api.mock.calls.every(([r]) =>
        ["snapshot", "taskActivity"].includes(r.action.kind),
      ),
    ).toBe(true);
  },
);

it("keeps an image-only send visibly uncertain without storing its payload", async () => {
  const media = (await import("./draft")).composerDraft(
    "reload",
    4,
    false,
    () => 1,
  );
  media.edit("[Image #1]");
  media.submitted({
    text: "[Image #1]",
    images: ["file-id"],
    generation: 2,
    request: media.request(),
  });
  expect(JSON.stringify(localStorage)).not.toMatch(/file-id|Image #/);
  api.mockResolvedValue(reply());
  await load("chat", false);
  expect(field().value).toBe("");
  expect(button().disabled).toBe(true);
  expect(screen.getByText(/original context is unavailable/)).toBeTruthy();
});

it("guards against incomplete metadata without treating it as ordinary text", async () => {
  const key = 'tyller.coordinator.draft:["reload",4]';
  localStorage.setItem(key, "\0tyller.pending.v1:{");
  api.mockResolvedValue(reply());
  await load("chat", false);
  expect(field().value).toBe("");
  expect(button().disabled).toBe(true);
  fireEvent.click(screen.getByText("Discard draft"));
  solid.flush();
  expect(localStorage.getItem(key)).toBeNull();
});

it("does not clear a newer identical edit on a retained chat when an old receipt arrives", async () => {
  const { recalledDraft } = await import("./recall");
  const original = recalledDraft(scope, false);
  original.edit("identical");
  solid.flush();
  original.submitted({
    request: original.media.request(),
    text: "identical",
    generation: 2,
  });
  const second = recalledDraft(scope, false);
  second.edit("different");
  second.edit("identical");
  solid.flush();
  original.accepted({ text: "identical" });
  original.media.setSending(false);
  solid.flush();
  expect(second.draft()).toBe("identical");
  expect(localStorage.getItem('tyller.coordinator.draft:["reload",4]')).toBe(
    "identical",
  );
});

it.each(["chat", "comment"] as const)(
  "keeps a mounted %s retry on its original device and grant",
  async (kind) => {
    const sent: ChatRequest[] = [];
    api.mockImplementation(async (input: ChatRequest) => {
      const a = input.action;
      if (a.kind === "taskActivity")
        return {
          kind: "activity",
          activity: { task: a.task, entries: [], earlier: false },
        };
      if (a.kind !== "commentTask" && a.kind !== "sendMessage") return reply();
      sent.push(input);
      if (sent.length === 1) throw Error("lost receipt");
      return {
        kind: "accepted",
        turn: "one",
        request:
          a.kind === "commentTask"
            ? `comment/${a.task}/${a.request}`
            : a.request,
      };
    });
    await load(kind, true);
    const { setRemoteContext } = await import("@/core/remoteWorkspace");
    function pair(device: string, epoch: string, doc = "c") {
      setRemoteContext({
        session: {
          id: doc.repeat(32),
          deviceName: "Phone",
          label: `remote-${device.repeat(16)}-12345678`,
          tab: "12345678",
          grantEpoch: epoch,
        },
        documentNonce: doc.repeat(32),
        grant: { input: true, tabs: true, app: true },
      });
      solid.flush();
    }
    pair("a", "1");
    await screen.findByRole("textbox");
    fireEvent.input(field(), { target: { value: "Original only" } });
    solid.flush();
    await waitFor(() => expect(button().disabled).toBe(false));
    button().click();
    await screen.findByText(/Delivery uncertain/);
    for (const [device, epoch] of [
      ["a", "2"],
      ["b", "1"],
    ]) {
      const old = button();
      pair(device, epoch);
      old.click();
      await screen.findByRole("textbox");
      expect(field().value).toBe("");
      expect(button().disabled).toBe(true);
      button().click();
      solid.flush();
      expect(sent).toHaveLength(1);
      fireEvent.input(field(), { target: { value: "Only on replacement" } });
      solid.flush();
    }
    pair("a", "1", "d");
    await screen.findByText(/Delivery uncertain/);
    expect(field().value).toBe("Original only");
    await waitFor(() => expect(button().disabled).toBe(false));
    button().click();
    await waitFor(() => expect(field().value).toBe(""));
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
  },
);
