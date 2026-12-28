// @vitest-environment jsdom

import type { ChatRequest } from "@/core/bindings";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { record, reply } from "./fixtures";

const { request, remote } = vi.hoisted(() => ({
  request: vi.fn(),
  remote: vi.fn(),
}));
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/remoteWorkspace", async (original) => ({
  ...(await original<typeof import("@/core/remoteWorkspace")>()),
  isRemoteWorkspace: remote,
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  localStorage.clear();
});

const path = "/work/Space/IDrouter/README.md";
function mount(canApprove: boolean) {
  const data = reply({
    state: "awaitingApproval",
    activeTurn: "t",
    change: {
      activationEpoch: 4,
      generation: 2,
      revision: 4,
      activity: "tool:file_read",
      activityAt: 1,
    },
    page: {
      nextBefore: null,
      records: [
        {
          ...record(1, ""),
          item: { kind: "user", text: "Read this file", fingerprint: "" },
        },
        {
          ...record(2, ""),
          item: { kind: "turn", state: "running", reason: null },
        },
        {
          ...record(3, ""),
          item: { kind: "turn", state: "awaitingApproval", reason: null },
        },
        {
          ...record(4, ""),
          item: {
            kind: "tool",
            name: "file_read",
            summary: "Awaiting approval",
            allowed: false,
          },
        },
      ],
    },
  });
  data.access.rights = { ...data.access.rights, approve: canApprove };
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "policy"
      ? {
          kind: "policy",
          rows:
            action.edit.kind === "list"
              ? [
                  {
                    id: "pending",
                    pending: true,
                    detail: `Read · "${path}"`,
                    remaining: 90,
                    task: null,
                  },
                ]
              : [],
        }
      : { ...data, policy_access: canApprove },
  );
  render(() => <CoordinatorChat spaceId="test" activationEpoch={4} />);
}
it.each([false, true])(
  "shows direct review in the full chat with remote=%s",
  async (browser) => {
    remote.mockReturnValue(browser);
    mount(true);
    await screen.findByText("Waiting for your approval");
    const card = await screen.findByRole("group", { name: "Approval request" });
    expect(card.textContent).toContain(path);
    expect(screen.queryByText(/Read file…|No recent update/)).toBeNull();
    expect(screen.getByRole("textbox")).toBeTruthy();
    expect(screen.getByText("Deny")).toBeTruthy();
    fireEvent.click(screen.getByText("Allow once"));
    await waitFor(() =>
      expect(request).toHaveBeenCalledWith(
        expect.objectContaining({
          action: {
            kind: "policy",
            generation: 2,
            edit: { kind: "decide", id: "pending", choice: "once" },
          },
        }),
      ),
    );
  },
);
it("tells a viewer who can act without requesting private policy rows", async () => {
  remote.mockReturnValue(true);
  mount(false);
  await screen.findByText(/Space owner needs to approve/);
  expect(screen.queryByText("Allow once")).toBeNull();
  expect(request.mock.calls.some(([r]) => r.action.kind === "policy")).toBe(
    false,
  );
});
