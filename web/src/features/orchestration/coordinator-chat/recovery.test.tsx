// @vitest-environment jsdom

import type {
  ChatRequest,
  ChatRecord_Serialize as Record,
} from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { coordinatorReply, pendingReply } from "../tests/fixtures/coordinator";
import { record, reply } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  request.mockReset();
  localStorage.clear();
});

const mount = () =>
  render(() => <CoordinatorChat spaceId="recover" activationEpoch={4} />);
const message: Record = {
  ...record(1, ""),
  item: { kind: "user", text: "My request", fingerprint: "" },
};
function failure(reason: string, partial: boolean) {
  const records: Record[] = [message];
  if (partial) records.push(record(2, "A partial answer", true));
  records.push({
    ...record(3, ""),
    source: reason === "interrupted" ? "restart" : "bot",
    item: { kind: "turn", state: "uncertain", reason },
  });
  return reply({ page: { records, nextBefore: null }, state: "uncertain" });
}

it("preserves the partial answer and draft across interruption and remount without sending", async () => {
  const [revision, update] = createSignal(1);
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "listModels")
      return { kind: "models", engine: "codex", models: [] };
    return revision() === 1
      ? reply({ activeTurn: "t", state: "running" })
      : failure("interrupted", true);
  });
  mount();
  const box = await screen.findByRole("textbox");
  fireEvent.input(box, { target: { value: "Still typing" } });
  update(2);
  flush();
  cleanup();
  mount();
  await screen.findByText("My request");
  expect(screen.getByText("A partial answer")).toBeTruthy();
  expect(screen.getByText("Continue")).toBeTruthy();
  const restored = screen.getByRole("textbox") as HTMLTextAreaElement;

  expect(restored.value).toBe("Still typing");

  expect(
    request.mock.calls.every(([r]) =>
      ["snapshot", "listModels"].includes(r.action.kind),
    ),
  ).toBe(true);
});

it("distinguishes a queued message lost before delivery", async () => {
  const data = failure("not_delivered", false);
  data.snapshot.page.records[1].item = {
    kind: "turn",
    state: "cancelled",
    reason: "not_delivered",
  };
  request.mockResolvedValue(data);
  mount();
  await screen.findByText("Your message was not delivered.");
  expect(screen.getByText("My request")).toBeTruthy();
  expect(request).toHaveBeenCalledOnce();
});

it("warns about incomplete actions without offering to retry", async () => {
  request.mockResolvedValue(failure("effect_uncertain", true));
  mount();
  await screen.findByText(/Its outcome is unknown/);
  expect(screen.queryByText(/retry/i)).toBeNull();
  expect(request).toHaveBeenCalledOnce();
});

it("renders actual switch metadata, truncation and a legacy marker with no guesses", async () => {
  const data = reply({
    page: {
      nextBefore: null,
      records: [
        {
          ...record(1, ""),
          turn: null,
          item: { kind: "engineChanged", generation: 2 },
        },
        {
          ...record(2, ""),
          turn: null,
          engine: "claude",
          model: "sonnet",
          item: {
            kind: "engineChanged",
            generation: 3,
            handover: {
              from: "codex",
              model: "small",
              excerpts: 3,
              memory: true,
              cut: true,
            },
          },
        },
      ],
    },
  });
  request.mockResolvedValue(data);
  mount();
  await screen.findByText("Codex · small → Claude Code · sonnet");
  expect(screen.getByText("Switched to Codex · CLI default")).toBeTruthy();
  expect(screen.getAllByText(/history excerpts/)).toHaveLength(1);
  expect(screen.getByText(/3 history excerpts · Memory included/)).toBeTruthy();
  expect(screen.getByText(/Some context was cut/)).toBeTruthy();
});

function fresh(available: boolean, revision = 0) {
  const agents = pendingReply.access.agents.map((a, i) => ({
    ...a,
    available: i > 0 && available,
  }));
  return coordinatorReply({
    agents,
    ready: false,
    choiceRevision: revision,
    reason: "launcherUnavailable",
    action: available ? "chooseAgent" : "checkSettings",
  });
}

it("offers one explicit empty switch to the first ready agent and sends nothing", async () => {
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "setChoice")
      return { kind: "preview", review: "preview", cursor: 0, model: null };
    if (action.kind === "confirmEngine") return { kind: "changed" };
    return fresh(true);
  });
  render(() => <CoordinatorChat spaceId="recover" activationEpoch={0} />);
  const button = await screen.findByText("Use Claude Code");
  expect(screen.getByText(/Codex is unavailable/)).toBeTruthy();
  expect(request).toHaveBeenCalledOnce();
  fireEvent.click(button);
  await waitFor(() =>
    expect(request.mock.calls.map(([r]) => r.action.kind)).toEqual([
      "snapshot",
      "setChoice",
      "confirmEngine",
      "snapshot",
    ]),
  );
  expect(request.mock.calls[2][0].action).toMatchObject({
    engine: "claude",
    sharing: "emptyWithoutMemory",
  });
});

it.each([false, true])(
  "leaves no-ready and remembered choices alone, saved=%s",
  async (saved) => {
    request.mockResolvedValue(fresh(saved, saved ? 3 : 0));
    render(() => <CoordinatorChat spaceId="recover" activationEpoch={0} />);
    await screen.findByText(/Codex is unavailable/);
    expect(screen.queryByText("Use Claude Code")).toBeNull();
    if (!saved) expect(screen.getByText(/Check Space settings/)).toBeTruthy();
    expect(request).toHaveBeenCalledOnce();
  },
);

it("forgets submitted drafts and never restores them as a new message", async () => {
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "sendMessage"
      ? { kind: "accepted", request: action.request }
      : reply(),
  );
  mount();
  const input = await screen.findByRole("textbox");
  fireEvent.input(input, { target: { value: "only once" } });
  flush();
  fireEvent.click(screen.getByText("Send"));
  await waitFor(() => expect((input as HTMLTextAreaElement).value).toBe(""));
  cleanup();
  mount();
  const restored = await screen.findByRole("textbox");
  expect((restored as HTMLTextAreaElement).value).toBe("");
  expect(request.mock.calls.filter(([r]) => r.action.kind === "sendMessage")).toHaveLength(1);
});

it.each([
  ["codex", "CLI and code-mode helper"],
  ["claude", "CLI binary"],
  ["opencode", "CLI binary"],
  ["kilo", "CLI binary"],
  ["antigravity", "CLI binary"],
  ["commandcode", "Node and CLI package"],
  ["openclaude", "Node and CLI package"],
])("explains how to recover a changed %s installation", async (engine, files) => {
  const data = fresh(false, 1);
  data.snapshot.engine = engine;
  data.access.reason = "installChanged";
  request.mockResolvedValue(data);
  render(() => <CoordinatorChat spaceId="recover" activationEpoch={0} />);
  const status = await screen.findByText(/no longer matches the verified build/);
  expect(status.textContent).toContain(`Restore the verified ${files} on the host, then restart Tyller. The CLI may have updated itself. Full access uses the installed version.`);
  expect(screen.queryByText("Check again")).toBeNull();
  expect(screen.queryByText("Check Space settings.")).toBeNull();
});

it("continues the same turn without submitting the draft", async () => {
  const data = failure("interrupted", true);
  request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "continueReply") {
      expect(action.turn).toBe("t");
      return { kind: "changed", change: data.snapshot.change };
    }
    return data;
  });
  mount();
  fireEvent.click(await screen.findByText("Continue"));
  await waitFor(() => expect(request.mock.calls.filter(([r]) => r.action.kind === "continueReply")).toHaveLength(1));
  expect(request.mock.calls.some(([r]) => r.action.kind === "sendMessage")).toBe(false);
});

it("attributes the continuation once and hides the button while running", async () => {
  const data = failure("interrupted", true);
  data.snapshot.page.records.push({
    ...record(4, ""), item: {kind: "turn", state: "running", reason: "continuing"},
  });
  request.mockResolvedValue(data);
  mount();
  await screen.findByText("Continuing after Tyller restarted.");
  expect(screen.getByText(/Your message was not sent again\./)).toBeTruthy();
  expect(screen.queryByText("Tyller restarted during this reply.")).toBeNull();
  expect(screen.getAllByText("My request")).toHaveLength(1);
  expect(screen.queryByText("Continue")).toBeNull();
});

it("replaces an active continuation with a single past-tense notice", async () => {
  const data = failure("interrupted", true);
  data.snapshot.page.records.push(
    { ...record(4, ""), item: { kind: "turn", state: "running", reason: "continuing" } },
    { ...record(5, ""), item: { kind: "turn", state: "completed", reason: null } },
  );
  data.snapshot.state = "completed";
  request.mockResolvedValue(data);
  mount();
  await screen.findByText("Continued after Tyller restarted.");
  expect(screen.queryByText(/Continuing|during this reply|not sent again/)).toBeNull();
  expect(screen.queryByText("Continue")).toBeNull();
});

it("explains the missing attachment before manual continuation", async () => {
  request.mockResolvedValue(failure("image_unavailable", true));
  mount();
  await screen.findByText(/Continue without images/);
  expect(screen.getByText("Continue")).toBeTruthy();
});

it("says the agent was silent and still offers Continue", async () => {
  request.mockResolvedValue(failure("engine_silent", true));
  mount();
  await screen.findByText("Codex was silent for 30 minutes, so Tyller stopped this reply.");
  expect(screen.queryByText(/restarted/)).toBeNull();
  expect(screen.getByText("Continue")).toBeTruthy();
});

it("keeps the silence wording after the reply continued", async () => {
  const data = failure("engine_silent", true);
  data.snapshot.page.records.push(
    { ...record(4, ""), item: { kind: "turn", state: "running", reason: "continuing" } },
    { ...record(5, ""), item: { kind: "turn", state: "completed", reason: null } },
  );
  data.snapshot.state = "completed";
  request.mockResolvedValue(data);
  mount();
  await screen.findByText("Continued after Codex was silent for 30 minutes.");
  expect(screen.queryByText("Continue")).toBeNull();
});

it.each([
  [null, "bot", "This reply stopped before it finished."],
  ["manual", "host", "This reply stopped before it finished."],
  ["restart", "bot", "Tyller restarted during this reply."],
  ["interrupted", "restart", "Tyller restarted during this reply."],
  ["engine_exit", "bot", "Codex closed during this reply."],
])("names the stored stop %s from %s", async (reason, source, text) => {
  const data = failure(reason as string, true);
  data.snapshot.page.records.at(-1)!.source = source!;
  request.mockResolvedValue(data);
  mount();
  await screen.findByText(text!);
  expect(screen.getByText("Continue")).toBeTruthy();
});
