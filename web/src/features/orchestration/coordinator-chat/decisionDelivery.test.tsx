// @vitest-environment jsdom
import type { ChatReply_Serialize as Reply } from "@/core/bindings";
import { writeClipboardText } from "@/core/textClipboard";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TaskItemRow } from "../TaskItemRow";
import type { TaskItem, WorkerSession } from "../WorkerPanel";
import { chatRequest } from "./chatRequest";
import { ownerQuestions } from "./OwnerQuestion";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
vi.mock("./attachments/transfer", () => ({
  upload: vi.fn(async () => "image-handle"),
}));
vi.mock("./attachments/encode", () => ({
  encode: vi.fn(async (blob: Blob) => blob),
}));
vi.mock("@/core/textClipboard", () => ({
  writeClipboardText: vi.fn(async () => {}),
}));
function delayed() {
  let resolve!: (value: Reply) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<Reply>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}
const api = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
const task = {
  id: 2,
  revision: 3,
  createdAt: 23,
  status: "needs_you",
  title: "Ship",
  decision: {
    revision: 3,
    question: "Ship?",
    choices: ["Today", "Tomorrow"],
    confirm: false,
  },
} satisfies TaskItem;
const snapshot = {
  kind: "snapshot",
  access: { ready: true, choiceRevision: 1, rights: {} },
  snapshot: {
    imageSupport: "supported",
    available: true,
    canAssign: true,
    readOnly: false,
    change: { generation: 1 },
  },
} as unknown as Reply;
const received = {
  kind: "accepted",
  request: "answer/2/3",
  turn: "one",
} as const;
const sent = () => api.mock.calls.filter(([, a]) => a.kind === "answerTask");
const send = () =>
  screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
const back = () =>
  screen.getByRole<HTMLButtonElement>("button", { name: "Back" });
const input = () => screen.getByRole<HTMLTextAreaElement>("textbox");

beforeEach(() => {
  api.mockImplementation(async (_, a) =>
    a.kind === "snapshot" ? snapshot : received,
  );
});
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  localStorage.clear();
});

function mount(view: string, first: TaskItem = task) {
  const [current, update] = createSignal(first);
  const [where, move] = createSignal(scope);
  const [allowed, permit] = createSignal(true);
  const session = {
    get scope() {
      return where();
    },
    props: {},
    worktreeRoot: () => undefined,
    busy: () => false,
    continuing: () => undefined,
    confirmStop: () => undefined,
    catalog: () => ({ canSetStatus: allowed(), tasks: [current()] }),
    runs: () => [],
  } as unknown as WorkerSession;
  const ui = render(() => {
    if (view === "card")
      return (
        <TaskItemRow
          opened
          task={current()}
          session={session}
          now={100}
          onOpen={vi.fn()}
        />
      );
    const questions = ownerQuestions(
      scope,
      () => session,
      () => [],
      () => undefined,
      () => !allowed(),
    );
    return <questions.Earlier />;
  });
  return { update, move, permit, ...ui };
}

async function compose(choice = "Other") {
  fireEvent.click(screen.getByText(choice));
  flush();
  fireEvent.input(await screen.findByRole("textbox"), {
    target: { value: "Wait for QA" },
  });
  flush();
  await waitFor(() => expect(send().disabled).toBe(false));
}
function submit(double = false) {
  const button = send();
  button.focus();
  fireEvent.click(button);
  if (double) fireEvent.click(button);
  flush();
}
const replacement = {
  ...task,
  revision: 4,
  decision: { ...task.decision, revision: 4, question: "Archive instead?" },
};
it.each(["card", "chat"])(
  "cancels A during a slow snapshot when B replaces it in %s",
  async (view) => {
    const ui = mount(view);
    await compose();
    const gate = delayed();
    api.mockReturnValueOnce(gate.promise);
    submit();
    expect(
      api.mock.calls.filter(([, a]) => a.kind === "snapshot"),
    ).toHaveLength(2);
    ui.update(replacement);
    flush();
    expect(screen.getByText("Archive instead?")).toBeTruthy();
    gate.resolve(snapshot);
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    expect(sent()).toEqual([]);
    fireEvent.click(screen.getByText("Other"));
    flush();
    await screen.findByRole("textbox");
    expect(input().value).toBe("");
  },
);
it.each(["card", "chat"])(
  "locks Back throughout one delivery in %s",
  async (view) => {
    mount(view);
    await compose();
    const gate = delayed();
    api.mockImplementation(async (_, a) =>
      a.kind === "snapshot" ? snapshot : gate.promise,
    );
    submit(true);
    await waitFor(() => expect(sent().length).toBeGreaterThan(0));
    const blocked = back().disabled;
    const status = screen.queryByText("Sending answer…")?.getAttribute("role");
    fireEvent.click(back());
    flush();
    const another = screen.queryByText("Today");
    if (another) fireEvent.click(another);
    gate.resolve(received);
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    expect(sent()).toHaveLength(1);
    expect(blocked).toBe(true);
    expect(status).toBe("status");
  },
);
it.each(["card", "chat"])(
  "refocuses refused changes and retries only explicitly in %s",
  async (view) => {
    mount(view, {
      ...task,
      decision: {
        ...task.decision,
        confirm: true,
        choices: ["Approve", "Needs changes"],
      },
    });
    await compose("Needs changes");
    api
      .mockResolvedValueOnce(snapshot)
      .mockRejectedValueOnce("already answered");
    submit();
    await screen.findByText(/already answered/);
    expect(input().value).toBe("Wait for QA");
    expect(document.activeElement === input()).toBe(true);
    expect(sent()).toHaveLength(1);
    submit();
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    expect(sent().map(([, a]) => a)).toEqual(
      Array(2).fill({
        kind: "answerTask",
        task: 2,
        revision: 3,
        close: false,
        text: "Wait for QA",
      }),
    );
  },
);

it.each(["card", "chat"])(
  "offers the losing device's text only on its original task in %s",
  async (view) => {
    const ui = mount(view);
    await compose();
    const gate = delayed();
    api.mockResolvedValueOnce(snapshot).mockReturnValueOnce(gate.promise);
    submit();
    await waitFor(() => expect(sent()).toHaveLength(1));
    // Simulate a second device winning the same revision before this
    // client's in-flight request reaches the host.
    const other = await chatRequest(scope, {
      kind: "answerTask",
      task: 2,
      revision: 3,
      text: "Today",
      close: false,
    });
    expect(other).toEqual(received);
    expect(
      sent().map(([, a]) => a.kind === "answerTask" && [a.revision, a.text]),
    ).toEqual([
      [3, "Wait for QA"],
      [3, "Today"],
    ]);
    ui.update({
      ...task,
      status: "in_progress",
      revision: 4,
      decision: { ...task.decision, answer: "Today" },
    });
    flush();
    expect(screen.queryByRole("textbox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Copy draft" }));
    expect(writeClipboardText).toHaveBeenCalledWith("Wait for QA");
    ui.update(replacement);
    flush();
    await compose();
    gate.reject(Error("already answered"));
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    expect(input().value).toBe("Wait for QA");
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Discard draft" }));
    flush();
    expect(screen.queryByText("Copy draft")).toBeNull();
    expect(sent()).toHaveLength(2);
  },
);

it.each([
  "Space",
  "activation",
  "task",
  "identity",
  "revision",
  "permission",
  "unmount",
])("aborts a slow submission on changed %s", async (change) => {
  const ui = mount("card");
  await compose();
  const gate = delayed();
  api.mockReturnValueOnce(gate.promise);
  submit();
  if (change === "Space") ui.move({ ...scope, spaceId: "elsewhere" });
  if (change === "activation") ui.move({ ...scope, activationEpoch: 8 });
  if (change === "identity") ui.update({ ...task, createdAt: 42 });
  if (change === "task") ui.update({ ...task, id: 4 });
  if (change === "revision") ui.update({ ...task, revision: 4 });
  if (change === "permission") ui.permit(false);
  if (change === "unmount") ui.unmount();
  flush();
  gate.resolve(snapshot);
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  expect(sent()).toHaveLength(0);
  if (
    change === "Space" ||
    change === "activation" ||
    change === "task" ||
    change === "identity"
  ) {
    fireEvent.click(screen.getByText("Other"));
    flush();
    await screen.findByRole("textbox");
    expect(input().value).toBe("");
  }
});

it("never approves a replacement plan while feedback is waiting for a snapshot", async () => {
  const plan = {
    approved: false,
    goal: "Export CSV",
    verify: "Test CSV",
    parts: [],
  };
  const ui = mount("card", {
    ...task,
    plan,
    decision: {
      ...task.decision,
      planApproval: true,
      choices: ["Start with this plan", "Change the plan"],
    },
  });
  await compose("Change the plan");
  const gate = delayed();
  api.mockReturnValueOnce(gate.promise);
  submit();
  ui.update({ ...replacement, plan: { ...plan, goal: "Export JSON" } });
  flush();
  gate.resolve(snapshot);
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  expect(sent()).toHaveLength(0);
  expect(screen.getByText("Export JSON")).toBeTruthy();
  expect(screen.getByText("Copy draft")).toBeTruthy();
});

it.each(["replaced", "refused"])(
  "keeps the image on the original %s decision",
  async (result) => {
    vi.stubGlobal(
      "URL",
      class extends URL {
        static createObjectURL = vi.fn(() => "blob:preview");
        static revokeObjectURL = vi.fn();
      },
    );
    try {
      const ui = mount("chat");
      await compose();
      fireEvent.change(screen.getByLabelText("Choose images"), {
        target: {
          files: [
            new File(["data"], "private-path.png", { type: "image/png" }),
          ],
        },
      });
      flush();
      await waitFor(() => expect(send().disabled).toBe(false));
      expect(screen.getByLabelText("Remove image 1")).toBeTruthy();
      if (result === "replaced") {
        const gate = delayed();
        api.mockReturnValueOnce(gate.promise);
        submit();
        expect(back().disabled).toBe(true);
        ui.update(replacement);
        flush();
        gate.resolve(snapshot);
        await compose();
        expect(sent()).toHaveLength(0);
        expect(screen.queryByLabelText("Remove image 1")).toBeNull();
        fireEvent.click(screen.getByText("Discard draft"));
        flush();
        return;
      }
      api.mockResolvedValueOnce(snapshot).mockRejectedValueOnce("offline");
      submit(true);
      await screen.findByRole("alert");
      expect(sent()).toHaveLength(1);
      expect(screen.getByLabelText("Remove image 1")).toBeTruthy();
      expect(input().value).toContain("[Image #1]");
      expect(JSON.stringify(localStorage)).not.toMatch(
        /private-path|image-handle|Image #/,
      );
      submit(true);
      await screen.findByText(/You ·/);
      expect(sent()).toHaveLength(2);
      expect(sent()[0][1]).toMatchObject({
        task: 2,
        revision: 3,
        close: false,
        images: ["image-handle"],
        choiceRevision: 1,
      });
      expect(sent()[1]).toEqual(sent()[0]);
      expect(localStorage.length).toBe(0);
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

it("keeps a simultaneous chat choice locked while the card is still checking access", async () => {
  mount("card");
  await compose();
  const gate = delayed();
  api.mockReturnValueOnce(gate.promise);
  submit();
  const chat = mount("chat");
  const option = chat.container.querySelector<HTMLButtonElement>(
    '[aria-label="Answers"] button',
  );
  if (!option) throw Error("Missing choice");
  expect(option.disabled).toBe(true);
  fireEvent.click(option);
  flush();
  expect(sent()).toEqual([]);
  gate.resolve(snapshot);
  await screen.findByText(/You · Wait for QA/);
  expect(sent()).toHaveLength(1);
});

it("requires explicit plan approval even when the draft matches the approval label", async () => {
  const plan = {
    approved: false,
    goal: "Export CSV",
    verify: "Test CSV",
    parts: [],
  };
  mount("card", {
    ...task,
    plan,
    decision: {
      ...task.decision,
      planApproval: true,
      choices: ["Start with this plan", "Change the plan"],
    },
  });
  await compose("Change the plan");
  fireEvent.input(input(), { target: { value: " Start with this plan " } });
  flush();
  submit();
  await screen.findByText(/Use the plan buttons/);
  expect(sent()).toEqual([]);
  fireEvent.click(back());
  flush();
  fireEvent.click(screen.getByText("Start with this plan"));
  flush();
  expect(sent()).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: /^Send answer/ }));
  await screen.findByText(/You · Start with this plan/);
  expect(sent()).toEqual([
    [
      scope,
      {
        kind: "answerTask",
        revision: 3,
        task: 2,
        text: "Start with this plan",
        approvePlanRevision: 3,
        close: false,
      },
    ],
  ]);
});

it("isolates a late valid receipt from the new question's draft and focus", async () => {
  const ui = mount("card");
  await compose();
  const gate = delayed();
  api.mockResolvedValueOnce(snapshot).mockReturnValueOnce(gate.promise);
  submit();
  await waitFor(() => expect(sent()).toHaveLength(1));
  ui.update(replacement);
  flush();
  await compose();
  fireEvent.input(input(), { target: { value: "Keep the archive" } });
  flush();
  expect(screen.getByText("Copy draft")).toBeTruthy();
  gate.resolve(received);
  await waitFor(() => expect(screen.queryByText("Copy draft")).toBeNull());
  expect(input().value).toBe("Keep the archive");
  expect(document.activeElement === input()).toBe(true);
  expect(sent()).toHaveLength(1);
});
