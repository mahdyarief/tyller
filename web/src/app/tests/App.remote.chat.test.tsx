// @vitest-environment jsdom

import { setRemoteContext } from "@/core/remoteWorkspace";
import { CoordinatorChat } from "@/features/orchestration/CoordinatorChat";
import {
  record,
  reply as snapshot,
} from "@/features/orchestration/coordinator-chat/fixtures";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const reply = (options: Parameters<typeof snapshot>[0] = {}) =>
  snapshot({ canAssign: false, canStop: false, ...options });
const api = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: api.invoke,
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => token,
}));
const [token, connect] = createSignal<string | undefined>("open");
beforeEach(() => {
  connect("open");
  setRemoteContext({
    session: { id: "test", label: "client" },
    documentNonce: "synthetic",
    grant: { input: true, tabs: true, app: true },
  });
});
afterEach(() => {
  cleanup();
  setRemoteContext(null);
  api.invoke.mockReset();
});
const mount = () =>
  render(() => <CoordinatorChat spaceId="test" activationEpoch={4} />);

it("does not infer assign or stop from browser input rights", async () => {
  api.invoke.mockResolvedValue(reply({ activeTurn: "t" }));
  mount();
  await screen.findByText("Hello");
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.queryByText("Stop reply")).toBeNull();
  expect(
    api.invoke.mock.calls.every(
      ([, args]) => args.request.action.kind === "snapshot",
    ),
  ).toBe(true);
});

it("targets Stop by turn and generation independently of assign", async () => {
  api.invoke.mockResolvedValue(reply({ activeTurn: "live", canStop: true }));
  mount();
  fireEvent.click(await screen.findByText("Stop reply"));
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(
    api.invoke.mock.calls.some(
      ([cmd, args]) =>
        cmd === "coordinator_chat" && args.request.action.kind === "stop",
    ),
  ).toBe(true);
  expect(
    api.invoke.mock.calls.find(
      ([, args]) => args.request.action.kind === "stop",
    )?.[1].request,
  ).toEqual({
    spaceId: "test",
    activationEpoch: 4,
    action: { kind: "stop", turn: "live", generation: 2 },
  });
  await screen.findByText(/Stop was not confirmed/);
});

it("refetches after disconnection without an event and removes revoked controls", async () => {
  api.invoke.mockResolvedValue(reply({ canAssign: true, activeTurn: "t" }));
  mount();
  await screen.findByRole("textbox");
  expect(screen.queryByText("Stop reply")).toBeNull();
  connect(undefined);
  flush();
  expect(screen.getByText(/Disconnected/)).toBeTruthy();
  api.invoke.mockResolvedValue(
    reply({ page: { records: [record(3, "Recovered")], nextBefore: null } }),
  );
  connect("new");
  flush();
  await screen.findByText("Recovered");
  expect(screen.queryByRole("textbox")).toBeNull();
});

it("keeps rejected requests out of the UI and allows a fresh read", async () => {
  api.invoke
    .mockRejectedValueOnce(Error("internal detail"))
    .mockResolvedValue(reply());
  mount();
  await screen.findByText("Chat unavailable.");
  expect(screen.queryByText(/internal detail/)).toBeNull();
  fireEvent.click(screen.getByText("Retry"));
  await waitFor(() => expect(screen.getByText("Hello")).toBeTruthy());
});

it("shows a Space pause to viewers without exposing policy or wake controls", async () => {
  api.invoke.mockResolvedValue({
    ...reply(),
    policy_access: false,
    wake: {
      enabled: true, canManage: false, hourly: 12, daily: 48,
      hourUsed: 1, dayUsed: 1, paused: "Waiting for a person to decide a direct action",
    },
  });
  mount();
  fireEvent.click(await screen.findByLabelText("Chat settings"));
  fireEvent.click(await screen.findByText("Advanced…"));
  await screen.findByText(/Waiting for a person/);
  expect(screen.queryByLabelText("Enable automatic turns")).toBeNull();
  expect(screen.queryByLabelText("Direct actions")).toBeNull();
  expect(screen.queryByText("Allow once")).toBeNull();
  expect(api.invoke.mock.calls.every(([, args]) => args.request.action.kind === "snapshot")).toBe(true);
});

it("drops the stop as a current state once the reply runs again and when it ends", async () => {
  const turn = (seq: number, state: "uncertain" | "running" | "completed", reason: string | null = null) => ({
    ...record(seq, ""), item: { kind: "turn" as const, state, reason },
  });
  const user = {
    ...record(1, ""), source: "web", item: { kind: "user" as const, text: "Fix it", fingerprint: "" },
  };
  const records = [user, turn(2, "uncertain", "restart")];
  const show = (state: "uncertain" | "running" | "completed") => {
    cleanup();
    api.invoke.mockResolvedValue(reply({ canAssign: true, state, page: { records: [...records], nextBefore: null } }));
    mount();
  };
  show("uncertain");
  await screen.findByText("Tyller restarted during this reply.");
  records.push(turn(3, "running", "continuing"));
  show("running");
  await screen.findByText(/Continuing after Tyller restarted\./);
  expect(screen.queryByText(/during this reply/)).toBeNull();
  records.push(turn(4, "completed"));
  show("completed");
  await screen.findByText("Continued after Tyller restarted.");
  expect(screen.queryByText(/Continuing|during this reply/)).toBeNull();
});

it("shows the task the host made on every device, without a button to track it", async () => {
  const records = [
    { ...record(1, ""), source: "web", item: { kind: "user" as const, text: "Fix it", fingerprint: "" } },
    { ...record(2, ""), item: {
      kind: "effectEnded" as const, operation: "track_turn", receipt: '{"auto":true,"task":12}', success: true,
    } },
    { ...record(3, ""), item: { kind: "turn" as const, state: "completed" as const, reason: null } },
  ];
  api.invoke.mockResolvedValue(reply({ canAssign: true, state: "completed", page: { records, nextBefore: null } }));
  for (let device = 0; device < 2; device++) {
    mount();
    expect((await screen.findByLabelText("Tracked task")).textContent).toContain("#12 Fix it");
    expect(screen.queryByText("Track as task")).toBeNull();
    cleanup();
  }
  expect(api.invoke.mock.calls.every(([, args]) => args.request.action?.kind !== "addTask")).toBe(true);
});
