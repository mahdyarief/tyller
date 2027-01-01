// @vitest-environment jsdom

import type { ChatDelegation, ChatRequest } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, Show } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import ApprovalBar from "../ApprovalBar";
import { CoordinatorChat } from "../CoordinatorChat";
import { record } from "../coordinator-chat/fixtures";
import type { WorkerSession } from "../WorkerPanel";
import { coordinatorReply } from "./fixtures/coordinator";

const api = vi.hoisted(() => ({ workspace: vi.fn(), request: vi.fn() }));
vi.mock("@/core/bindings", () => ({
  commands: { coordinatorChat: api.request },
}));
vi.mock("@/core/commands", () => ({
  commands: { workspaceCommand: api.workspace },
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "online",
}));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

const prompt = "Send a worker to check marker.txt";
function mount(
  id: string,
  initial: ChatDelegation,
  fail: boolean | "revoked" = false,
  signal = true,
  mcp = false,
) {
  const [epoch, change] = createSignal(initial === "allowWorkers" ? 0 : 1);
  const [proposal, propose] = createSignal(false);
  let delegation = initial;
  const team = { revision: 2, instructions: "keep", mcp };
  api.workspace.mockImplementation(async () => {
    delegation = mcp ? "available" : "allowCommands";
    change(1);
  });
  const send = vi.fn(async (request) => {
    if (request.kind === "settings") return { team };
    if (fail === "revoked") delegation = "askOwner";
    if (fail) throw Error("denied");
    delegation = "available";
    return { team: request.team };
  });
  api.request.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "sendMessage") {
      propose(true);
      return { kind: "accepted", request: action.request };
    }
    const ready = delegation === "available";
    const result = coordinatorReply({
      delegation,
      ready: delegation !== "disabled",
      rights: {
        ...coordinatorReply().access.rights,
        delegate: ready,
        manage: delegation !== "askOwner",
        send: delegation !== "disabled",
      },
    });
    return {
      ...result,
      snapshot: {
        ...result.snapshot,
        change: { ...result.snapshot.change, activationEpoch: epoch() },
        page: {
          nextBefore: null,
          records: [
            {
              ...record(1, ""),
              item: { kind: "user", text: prompt, fingerprint: "" },
            },
            record(
              2,
              signal ? "I need a worker.\n[[worker-permission]]" : "Hello",
            ),
          ],
        },
      },
    };
  });
  const key = JSON.stringify(["boot", id, 1]);
  const session = {
    key,
    send,
    props: { name: "Atlas", bootId: "boot" },
  } as unknown as WorkerSession;
  render(() => (
    <>
      <CoordinatorChat
        session={session}
        spaceId={id}
        activationEpoch={epoch()}
      />
      <Show when={proposal()}>
        <ApprovalBar
          key={key}
          elsewhere={false}
          spaceId={id}
          name="Atlas"
          bootId="boot"
          activationEpoch={1}
          send={async () => ({
            runs: [],
            proposals: [
              {
                id: "p",
                member: {
                  provider: "codex",
                  tabName: "marker",
                  title: "Check marker",
                  brief: "Read only",
                },
              },
            ],
          })}
        />
      </Show>
    </>
  ));
  return send;
}

it("requires one explicit click across activation and retries only on demand", async () => {
  const send = mount("fresh", "allowWorkers");
  await screen.findByText("Let the Coordinator start workers in Atlas?");
  expect(screen.queryByText(/\[\[worker-permission/)).toBeNull();
  expect(api.workspace).not.toHaveBeenCalled();
  const button = screen.getByText("Allow workers");
  fireEvent.click(button);
  fireEvent.click(button);
  const retry = await screen.findByText("Retry request");
  expect(api.workspace).toHaveBeenCalledOnce();
  expect(send).toHaveBeenCalledTimes(2);
  expect(send.mock.calls[1][0]).toMatchObject({
    activationEpoch: 1,
    kind: "saveSettings",
    team: { revision: 2, mcp: true, instructions: "keep" },
  });
  expect(screen.queryByText("Start worker")).toBeNull();
  fireEvent.click(retry);
  await screen.findByText("Start worker");
  expect(api.request).toHaveBeenCalledWith(
    expect.objectContaining({
      action: expect.objectContaining({ kind: "sendMessage", text: prompt }),
    }),
  );
});

it("needs only orchestration where nobody saved the tools off", async () => {
  const send = mount("default-on", "allowWorkers", false, true, true);
  fireEvent.click(await screen.findByText("Allow workers"));
  await screen.findByText("Retry request");
  expect(api.workspace).toHaveBeenCalledOnce();
  expect(send.mock.calls.some(([request]) => request.kind === "saveSettings")).toBe(false);
});

it("explains partial failure without retrying automatically", async () => {
  const send = mount("partial", "allowWorkers", true);
  fireEvent.click(await screen.findByText("Allow workers"));
  await screen.findByText(/Workers are enabled, but/);
  expect(send).toHaveBeenCalledTimes(2);
  expect(screen.queryByText("Retry request")).toBeNull();
});

it("only asks a non-manager to contact a manager", async () => {
  mount("guest", "askOwner");
  await screen.findByText(/Ask a Space manager to let/);
  expect(screen.queryByText(/agent commands|Allow workers/i)).toBeNull();
});

it("leaves explicit off alone", async () => {
  mount("disabled", "disabled");
  await screen.findByText(/I need a worker/);
  expect(screen.queryByLabelText("Worker permission")).toBeNull();
  expect(screen.queryByLabelText("Task tracking")).toBeNull();
  expect(api.workspace).not.toHaveBeenCalled();
});

it("keeps ordinary replies clear until the gear row is clicked", async () => {
  mount("ordinary", "allowCommands", false, false);
  await screen.findByText("Hello");
  expect(screen.queryByLabelText("Worker permission")).toBeNull();
  fireEvent.click(screen.getByLabelText("Chat settings"));
  fireEvent.click(await screen.findByRole("button", { name: "Set up worker approval" }));
  await waitFor(() => expect(screen.getByText("Allow workers")).toBeTruthy());
  expect(api.workspace).not.toHaveBeenCalled();
});

it("does not retry a write after Manage is revoked", async () => {
  const send = mount("revoked", "allowCommands", "revoked");
  fireEvent.click(await screen.findByText("Allow workers"));
  await screen.findByText(/Ask a Space manager to let/);
  expect(screen.queryByText("Allow workers")).toBeNull();
  expect(api.workspace).not.toHaveBeenCalled();
  expect(send).toHaveBeenCalledTimes(2);
});

it("does not write team settings when the first activation is rejected", async () => {
  const send = mount("conflict", "allowWorkers");
  api.workspace.mockRejectedValueOnce(Error("stale_context"));
  fireEvent.click(await screen.findByText("Allow workers"));
  await screen.findByText(/Could not confirm worker permission/);
  expect(send).not.toHaveBeenCalled();
  expect(screen.queryByText("Retry request")).toBeNull();
});
