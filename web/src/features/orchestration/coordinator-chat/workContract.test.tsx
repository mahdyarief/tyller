// @vitest-environment jsdom
import type { ChatReply_Serialize as Reply } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import TaskActivity from "../TaskActivity";
import fixture from "../tests/fixtures/work.json";
import type { WorkerSession } from "../WorkerPanel";
import { chatRequest } from "./chatRequest";
import { record, reply } from "./fixtures";
import { rows } from "./history";
import { OwnerQuestion } from "./OwnerQuestion";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
vi.mock("../approveGroup", () => ({ newRequestId: () => "again" }));

const api = vi.mocked(chatRequest);
const scope = { spaceId: "s", activationEpoch: 1 };
const task = {
  id: 1,
  title: "Release",
  revision: 3,
  status: "needs_you" as const,
  createdAt: 1,
};
afterEach(() => {
  cleanup();
  api.mockReset();
  localStorage.clear();
});

it.each(["answer", "approval"] as const)(
  "matches the host %s action and its earlier question revision",
  async (kind) => {
    const approval = kind === "approval";
    const decision = {
      revision: 2,
      planApproval: approval,
      question: approval ? "Should the work start with this plan?" : "When?",
      choices: approval
        ? ["Start with this plan", "Change the plan"]
        : ["Tomorrow"],
      confirm: false,
    };
    const plan = approval
      ? { goal: "Export CSV", verify: "Open file", parts: [], approved: false }
      : undefined;
    api.mockResolvedValue({
      ...fixture.answerReceipt,
      kind: "accepted",
      turn: "one",
    });
    render(() => (
      <OwnerQuestion scope={scope} task={{ ...task, decision, plan }} />
    ));
    fireEvent.click(screen.getByText(fixture[kind].text));
    flush();
    expect(api).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /^Send answer/ }));
    await screen.findByText(new RegExp(`You · ${fixture[kind].text}`));
    expect(api).toHaveBeenCalledExactlyOnceWith(scope, fixture[kind]);
  },
);

it("clears only the matching comment receipt from the host", async () => {
  const session = { scope, props: {} } as unknown as WorkerSession;
  api.mockImplementation(async (_, a) => {
    if (a.kind === "taskActivity")
      return {
        kind: "activity",
        activity: { task: 1, entries: [], earlier: false },
      };
    if (a.kind === "commentTask")
      return { ...fixture.commentReceipt, kind: "accepted", turn: "one" };
    return reply({
      change: { activationEpoch: 1, generation: 1, revision: 1 },
    }) as Reply;
  });
  render(() => (
    <TaskActivity
      task={{ ...task, status: "waiting" }}
      session={session}
      focus={1}
      comment
    />
  ));
  const field = await screen.findByRole<HTMLTextAreaElement>("textbox");
  fireEvent.input(field, { target: { value: fixture.comment.text } });
  flush();
  const send = screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
  await waitFor(() => expect(send.disabled).toBe(false));
  fireEvent.click(send);
  await waitFor(() => expect(field.value).toBe(""));
  expect(api.mock.calls.filter(([, a]) => a.kind === "commentTask")).toEqual([
    [scope, fixture.comment],
  ]);
});

it("attaches the reopened host receipt to its exact turn", () => {
  const user = {
    ...record(1, ""),
    source: "desktop",
    item: { kind: "user" as const, text: "Review the export", fingerprint: "" },
  };
  const saved = {
    ...record(2, ""),
    ...fixture.tracking,
    item: { ...fixture.tracking.item, kind: "effectEnded" as const },
  };
  expect(rows([user, saved])[0].tracked).toEqual({ task: 1, auto: true });
  expect(
    rows([user, { ...saved, turn: "different" }])[0].tracked,
  ).toBeUndefined();
});

it("keeps a replacement question with the same labels separate from plan approval", async () => {
  const decision = {
    revision: 2,
    question: "Should the work start with this plan?",
    choices: ["Start with this plan", "Change the plan"],
    confirm: false,
    planApproval: false,
  };
  const plan = {
    approved: false,
    goal: "Export CSV",
    verify: "Open file",
    parts: [],
  };
  api.mockResolvedValue({
    ...fixture.answerReceipt,
    kind: "accepted",
    turn: "one",
  });
  render(() => (
    <OwnerQuestion task={{ ...task, decision, plan }} scope={scope} />
  ));
  expect(screen.queryByText("Plan approval")).toBeNull();
  fireEvent.click(screen.getByText("Start with this plan"));
  flush();
  fireEvent.click(screen.getByRole("button", { name: /^Send answer/ }));
  await screen.findByText(/You · Start with this plan/);
  expect(api).toHaveBeenCalledExactlyOnceWith(scope, {
    ...fixture.answer,
    text: "Start with this plan",
  });
});
