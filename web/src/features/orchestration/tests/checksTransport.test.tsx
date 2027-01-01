// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { reply } from "../coordinator-chat/fixtures";
import type { WaitStatus } from "../taskChecks";
import type { WorkerSession } from "../WorkerPanel";

const api = vi.hoisted(() => ({
  call: vi.fn(),
  remote: false,
  topic: {} as object,
}));
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: api.call } }));
vi.mock("@/core/state", () => ({
  useTopic: () => api.topic,
  useStateStreamToken: () => () => "current",
}));
vi.mock("@/core/remoteWorkspace", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/core/remoteWorkspace")>()),
  isRemoteWorkspace: () => api.remote,
}));
afterEach(() => {
  cleanup();
  api.call.mockReset();
  api.remote = false;
  api.topic = {};
});
const task = {
  id: 5,
  revision: 3,
  title: "Release",
  status: "waiting",
  links: ["#12"],
};
const session = (spaceId: string) =>
  ({
    key: JSON.stringify(["boot", spaceId, 4]),
    scope: { spaceId, activationEpoch: 4 },
    props: { name: spaceId },
    catalog: () => ({ tasks: [task] }),
    runs: () => [],
  }) as unknown as WorkerSession;

it.each([false, true])(
  "sends and cancels one wait in the original Space through coordinatorChat, remote=%s",
  async (remote) => {
    api.remote = remote;
    let waits: WaitStatus[] = [];
    api.call.mockImplementation(async ({ action }) => {
      if (action.kind === "snapshot")
        return {
          ...reply(),
          wake: {
            waits,
            pullRepo: "github.com/o/r",
            canReadPull: true,
            canWait: true,
          },
        };
      if (action.kind === "waitTask")
        waits = [
          { ...action, state: "waiting", next: action.due, attempts: 0 },
        ];
      if (action.kind === "cancelWait")
        waits = waits.map((w) => ({
          ...w,
          state: "cancelled",
          at: 1800000000,
        }));
      return { kind: "changed", change: reply().snapshot.change };
    });
    const [space, select] = createSignal("Atlas");
    const current = session("Atlas"),
      other = session("Nova");
    render(() => (
      <CoordinatorChat
        spaceId={space()}
        activationEpoch={4}
        session={space() === "Atlas" ? current : other}
      />
    ));
    const open = async () =>
      fireEvent.click(
        await screen.findByRole("button", { name: /Checks and waits/ }),
      );
    const sent = () =>
      api.call.mock.calls
        .map(([r]) => r)
        .filter((r) => r.action.kind !== "snapshot");
    await open();
    const check = await screen.findByRole("button", {
      name: /Check pull request #12 once/,
    });
    expect(sent()).toEqual([]);
    fireEvent.click(check);
    fireEvent.click(check);
    flush();
    const cancel = await screen.findByRole("button", {
      name: /Cancel wait for Task #5/,
    });
    expect(sent()).toEqual([
      {
        spaceId: "Atlas",
        activationEpoch: 4,
        action: {
          kind: "waitTask",
          request: waits[0].request,
          task: 5,
          revision: 3,
          due: waits[0].due,
          trigger: "pull",
          link: "#12",
        },
      },
    ]);
    fireEvent.click(cancel);
    fireEvent.click(cancel);
    flush();
    await screen.findByText("Recent results (1)");
    expect(sent()[1]).toEqual({
      spaceId: "Atlas",
      activationEpoch: 4,
      action: { kind: "cancelWait", request: waits[0].request, task: 5 },
    });
    waits = [];
    select("Nova");
    flush();
    await open();
    expect(await screen.findByText("Checks and waits · Nova")).toBeTruthy();
    expect(screen.queryByText(/Recent results/)).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: /Refresh pull request #12/ }),
    );
    flush();
    await waitFor(() => expect(sent()).toHaveLength(3));
    expect(sent()[2]).toEqual({
      spaceId: "Nova",
      activationEpoch: 4,
      action: { kind: "readPull", task: 5, link: "#12" },
    });
  },
);

it("updates passive receipts without a journal revision and drops replies from old generations", async () => {
  const [change, set] = createSignal({ ...reply().snapshot.change, asks: 0 });
  api.topic = {
    get value() {
      return change();
    },
  };
  let reject!: (reason: string) => void;
  api.call.mockImplementation(async ({ action }) => {
    if (action.kind === "readPull")
      return new Promise((_, fail) => {
        reject = fail;
      });
    return {
      ...reply({ change: change() }),
      wake: {
        canReadPull: true,
        canWait: true,
        pullRepo: "github.com/o/r",
        waits: change().asks
          ? [
              {
                task: 5,
                revision: 3,
                request: "once",
                due: 600,
                trigger: "pull",
                link: "#12",
                state: "checked",
                at: 601,
                attempts: 1,
                next: null,
              },
            ]
          : [],
      },
    };
  });
  const current = session("Atlas");
  render(() => (
    <CoordinatorChat spaceId="Atlas" activationEpoch={4} session={current} />
  ));
  const open = async () =>
    fireEvent.click(
      await screen.findByRole("button", { name: /Checks and waits/ }),
    );
  await open();
  await screen.findByText(/No GitHub events/);
  set({ ...change(), asks: 1 });
  flush();
  await screen.findByText("Recent results (1)");
  fireEvent.click(screen.getByRole("button", { name: /Refresh pull request/ }));
  set({ ...change(), generation: 3 });
  flush();
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  reject("offline");
  await open();
  await screen.findByText(/No GitHub events/);
  expect(within(screen.getByRole("dialog")).queryByRole("alert")).toBeNull();
});
