import {
  type WorktreeCard_Serialize as Card,
  commands,
  type WorktreeRemoveReport_Serialize as Review,
  type TaskCreated_Serialize,
  type TaskRecord_Serialize,
} from "@/core/commands";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import WorkerWorktrees from "../WorkerWorktrees";

vi.mock("@/core/commands", () => ({
  commands: {
    settingsUpdate: vi.fn(),
    taskWorktreeView: vi.fn(),
    taskWorktreeAction: vi.fn(),
    gitListBranches: vi.fn(),
    taskWorktreeCreate: vi.fn(),
  },
}));

const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, listener: () => void) => {
    events.set(name, listener);
    return () => events.delete(name);
  },
}));
vi.mock("@/core/state", () => ({
  useTopic: () => ({ value: { autoRemoveWorkerWorktrees: true } }),
}));

const list = vi.mocked(commands.taskWorktreeView);
const action = vi.mocked(commands.taskWorktreeAction);
vi.mock("@/core/remoteWorkspace", () => ({
  hasFullAccess: () => false,
  isRemoteWorkspace: () => readOnly,
}));
let readOnly = false;
const create = vi.mocked(commands.taskWorktreeCreate);

afterEach(cleanup);
beforeEach(() => {
  action.mockReset().mockResolvedValue(null);
  readOnly = false;
  list.mockReset();
  create.mockReset();
});

const task = (patch: Partial<TaskRecord_Serialize>): TaskRecord_Serialize => ({
  id: "task-1",
  name: "feature",
  root: "/repo",
  path: "/repo/.tyller/worktrees/feature",
  branch: "task/feature",
  status: "active",
  port: 0,
  portCount: 0,
  snapshot: null,
  archiveScript: "",
  include: [],
  shared: [],
  sharedLinks: {},
  ...patch,
});

const createdResult = (
  record: TaskRecord_Serialize,
  patch: Partial<TaskCreated_Serialize> = {},
): TaskCreated_Serialize => ({
  task: record,
  env: {},
  setupScript: "",
  copied: [],
  shared: [],
  skipped: [],
  includeTruncated: false,
  ...patch,
});

function card(t: TaskRecord_Serialize, patch: Partial<Card> = {}): Card {
  return {
    id: t.id,
    name: t.name,
    branch: t.branch,
    path: t.path,
    checkout: {
      path: t.path,
      branch: t.branch,
      head: "abc",
      exists: true,
      bare: false,
      locked: false,
      prunable: false,
      detached: false,
      lockReason: null,
      prunableReason: null,
      isMain: false,
    },
    agent: null,
    taskId: null,
    base: null,
    revision: null,
    destination: null,
    reason: "unclaimed",
    inUse: false,
    canOpen: true,
    canForget: false,
    review: review(),
    ...patch,
  };
}

function review(patch: Partial<Review> = {}): Review {
  return {
    removed: false,
    branch: "task/feature",
    path: "/checkout",
    blockers: [],
    dirtyFiles: [],
    dirtyTotal: 0,
    untrackedCount: 0,
    ignoredTotal: 0,
    ignoredRegenerable: 0,
    ignoredIdentical: 0,
    ignoredFiles: [],
    lockReason: null,
    inconclusive: [],
    unmergedCommits: 0,
    ...patch,
  };
}

function setup(records: TaskRecord_Serialize[], onOpen = vi.fn()) {
  list.mockResolvedValueOnce(records.map((t) => card(t)));
  const view = render(() => (
    <WorkerWorktrees spaceId="s" root="/repo" onOpen={onOpen} />
  ));
  flush();
  return { view, onOpen };
}

it("lists isolated worktrees and opens one only on explicit click", async () => {
  const dirty = task({
    id: "dirty",
    name: "dirty",
    branch: "task/dirty",
    path: "/repo/.tyller/worktrees/dirty",
  });
  const { view, onOpen } = setup([dirty]);
  await view.findByText("task/dirty");
  expect(list).toHaveBeenCalledWith("/repo", "s");
  expect(onOpen).not.toHaveBeenCalled();
  expect(view.getByText("dirty")).toBeTruthy();
  fireEvent.click(view.getByText("Open workspace"));
  await waitFor(() =>
    expect(onOpen).toHaveBeenCalledWith("/repo/.tyller/worktrees/dirty"),
  );
});

it("creates from current HEAD without running the setup script and reports conflicts", async () => {
  const record = task({
    id: "new",
    name: "feature-x",
    branch: "task/feature-x",
  });
  const { view, onOpen } = setup([]);
  await view.findByText("No worktrees yet.");
  list.mockResolvedValueOnce([card(record)]);
  create.mockResolvedValueOnce(
    createdResult(record, {
      setupScript: "pnpm install",
      skipped: [{ path: "config.local", reason: "differs from source" }],
    }),
  );
  fireEvent.input(view.getByLabelText(/new worktree name/i), {
    target: { value: " feature-x " },
  });
  flush();
  fireEvent.click(view.getByText("Create worktree"));
  await waitFor(() =>
    expect(create).toHaveBeenCalledWith(
      "/repo",
      { name: "feature-x", base: null },
      null,
    ),
  );
  await view.findByText(/differs from source/);
  expect(view.container.textContent).toContain("Setup script was not run");
  expect(view.getByText("pnpm install")).toBeTruthy();
  expect(onOpen).not.toHaveBeenCalled();
  expect(list).toHaveBeenCalledTimes(2);
  expect(view.getAllByText("task/feature-x").length).toBe(2);
});

it("keeps dirty worktrees, shows a branch conflict and reloads", async () => {
  const dirty = task({
    id: "dirty",
    name: "dirty",
    branch: "task/dirty",
    path: "/repo/.tyller/worktrees/dirty",
  });
  const { view } = setup([dirty]);
  await view.findByText("task/dirty");
  create.mockRejectedValueOnce("branch task/dirty already exists");
  const input = view.getByLabelText(/new worktree name/i) as HTMLInputElement;
  fireEvent.input(input, { target: { value: "dirty" } });
  flush();
  fireEvent.click(view.getByText("Create worktree"));
  const alert = await view.findByRole("alert");
  expect(alert.textContent).toContain("already exists");
  expect(input.value).toBe("dirty");
  expect(view.getByText("/repo/.tyller/worktrees/dirty")).toBeTruthy();

  const second = task({ id: "second", name: "second", branch: "task/second" });
  list.mockResolvedValueOnce([card(dirty), card(second)]);
  fireEvent.click(view.getByRole("button", { name: "Reload" }));
  await view.findByText("task/second");
  expect(view.getByText("task/dirty")).toBeTruthy();
});

it("keeps listed worktrees when a reload fails", async () => {
  const dirty = task({ id: "dirty", name: "dirty", branch: "task/dirty" });
  const { view } = setup([dirty]);
  await view.findByText("task/dirty");
  list.mockRejectedValueOnce("git unavailable");
  fireEvent.click(view.getByRole("button", { name: "Reload" }));
  const alert = await view.findByRole("alert");
  expect(alert.textContent).toContain("git unavailable");
  expect(view.getByText("task/dirty")).toBeTruthy();
});

it("reloads the list when the workspace root changes", async () => {
  const [root, setRoot] = createSignal("/repo");
  list.mockResolvedValueOnce([card(task({ branch: "task/one" }))]);
  const view = render(() => (
    <WorkerWorktrees spaceId="s" root={root()} onOpen={vi.fn()} />
  ));
  flush();
  await view.findByText("task/one");
  list.mockResolvedValueOnce([
    card(task({ id: "two", name: "two", branch: "task/two" })),
  ]);
  setRoot("/other");
  flush();
  await view.findByText("task/two");
  expect(list).toHaveBeenLastCalledWith("/other", "s");
});

const managed: Partial<Card> = {
  agent: "Codex",
  taskId: 42,
  base: "a0b1c2d3e4",
  revision: "run:5",
  reason: "unknownProcess",
  destination: "refs/heads/main",
};

function cards(...items: Card[]) {
  list.mockResolvedValueOnce(items);
  const view = render(() => (
    <WorkerWorktrees spaceId="s" root="/repo" onOpen={vi.fn()} />
  ));
  flush();
  return view;
}

it.each([
  [{ inUse: true, reason: "exactMatch" }, "In use", /terminal/],
  [{ revision: null }, "Blocked", /worker exit/],
  [{ reason: "mismatchedBranch" }, "Blocked", /differs/],
  [{ reason: "interruptedCreation" }, "Orphaned", /interrupted/],
  [
    { review: review({ blockers: ["dirty"], dirtyTotal: 1 }) },
    "Blocked",
    /1 changed file/,
  ],
  [
    { review: review({ blockers: ["unmerged"], unmergedCommits: 2 }) },
    "Blocked",
    /2 commit/,
  ],
  [
    {
      review: review({
        blockers: ["inconclusive"],
        inconclusive: ["publication"],
      }),
    },
    "Blocked",
    /publication/,
  ],
] as const)("holds %o", async (patch, state, why) => {
  const view = cards(card(task({}), { ...managed, ...patch }));
  await view.findByText(state);
  expect(view.getByText(why)).toBeTruthy();
  expect(view.queryByText("Remove")).toBeNull();
});

it("confirms the exact checkout once, then invalidates a stale review", async () => {
  const view = cards(card(task({}), managed));
  await view.findByText("Settled");
  expect(view.getByText("#42 · feature")).toBeTruthy();
  expect(view.getByText("Codex")).toBeTruthy();
  expect(view.getByText("a0b1c2d3e4")).toBeTruthy();
  fireEvent.click(view.getByText("Remove"));
  const button = await view.findByText("Confirm removal");
  expect(action).not.toHaveBeenCalled();
  action.mockRejectedValueOnce("Task changed");
  fireEvent.click(button);
  fireEvent.click(button);
  await view.findByText("Task changed");
  expect(action).toHaveBeenCalledTimes(1);
  expect(action).toHaveBeenCalledWith("/repo", "s", {
    operation: "remove",
    path: task({}).path,
    id: "task-1",
    tip: "abc",
    branch: "task/feature",
    revision: "run:5",
    destination: "refs/heads/main",
  });
  expect((view.getByText("Remove") as HTMLButtonElement).disabled).toBe(true);
});

it("forgets only a missing record and reloads", async () => {
  const view = cards(
    card(task({}), {
      checkout: null,
      canOpen: false,
      reason: "missingFolder",
      canForget: true,
    }),
  );
  list.mockResolvedValueOnce([]);
  fireEvent.click(await view.findByText("Forget record"));
  expect(view.queryByText("Remove")).toBeNull();
  fireEvent.click(await view.findByText("Confirm forget"));
  await view.findByText("No worktrees yet.");
  expect(action).toHaveBeenCalledWith(
    "/repo",
    "s",
    expect.objectContaining({ operation: "forget", id: "task-1" }),
  );
});

it("shows unmanaged trees with the manual branch picker and no implicit confirmation", async () => {
  vi.mocked(commands.gitListBranches).mockResolvedValueOnce({
    branches: [],
  } as Awaited<ReturnType<typeof commands.gitListBranches>>);
  const view = cards(
    card(task({}), {
      id: null,
      name: null,
      review: review({
        blockers: ["inconclusive"],
        inconclusive: ["integration-ref"],
      }),
    }),
  );
  await view.findByText("Not managed by Tyller");
  fireEvent.click(view.getByText("Remove"));
  const button = await view.findByText("Confirm removal");
  expect((button as HTMLButtonElement).disabled).toBe(true);
  expect(action).not.toHaveBeenCalled();
});

it("permits inspection only for a viewer", async () => {
  readOnly = true;
  const view = cards(card(task({}), managed));
  await view.findByText("Settled");
  expect(view.queryByText("Remove")).toBeNull();
  expect(view.queryByText("Create worktree")).toBeNull();
  expect(view.queryByText("Open workspace")).toBeNull();
});

it("distinguishes a failed inspection from an empty list", async () => {
  list.mockRejectedValueOnce("Space access revoked");
  const view = render(() => (
    <WorkerWorktrees spaceId="s" root="/repo" onOpen={vi.fn()} />
  ));
  flush();
  expect(view.getByText("Checking worktrees…")).toBeTruthy();
  await view.findByText("Space access revoked");
  expect(view.queryByText("No worktrees yet.")).toBeNull();
  expect(view.queryByText("Remove")).toBeNull();
});

it("shows the host's final refusal even when the previous check was clean", async () => {
  const row = card(task({}), managed);
  const view = cards(row);
  list.mockResolvedValueOnce([row]);
  action.mockResolvedValueOnce(review({ blockers: ["openTab"] }));
  fireEvent.click(await view.findByText("Remove"));
  fireEvent.click(await view.findByText("Confirm removal"));
  await view.findByText(/close the tab or Space/);
  expect(list).toHaveBeenCalledTimes(2);
  expect(view.getByText("task/feature")).toBeTruthy();
});

it("refreshes held rows and orphans without a deletion control", async () => {
  const held = card(task({}), {
    pinned: true,
    runId: "test",
    taskId: 3,
    size: { bytes: 512, entries: 1, truncated: true },
    cacheStores: ["pnpm store"],
    history: [
      {
        at: 2,
        runId: "test",
        reason: "Kept worktree. Untracked files: 1.",
        tip: "abc",
        removed: false,
        branchKept: true,
      },
    ],
  });
  const orphan = card(task({}), {
    id: null,
    name: null,
    checkout: null,
    path: "/loose",
    canOpen: false,
    branch: null,
    review: null,
  });
  list.mockResolvedValueOnce([held, orphan]).mockResolvedValue([orphan]);
  const view = render(() => (
    <WorkerWorktrees spaceId="s" root="/repo" onOpen={vi.fn()} />
  ));
  await view.findByText("Orphan folder");
  expect(view.getByText(/At least 512 B on disk/).textContent).toContain(
    "pnpm store",
  );
  expect(view.getByText("Kept worktree. Untracked files: 1.")).toBeTruthy();
  expect(view.queryByText("Remove")).toBeNull();
  events.get("tyller:worktree-changed")?.();
  await waitFor(() => expect(view.queryByText("Pinned")).toBeNull());
  expect(list).toHaveBeenCalledTimes(2);
  fireEvent.click(view.getByRole("switch"));
  expect(commands.settingsUpdate).toHaveBeenCalledWith(
    { autoRemoveWorkerWorktrees: false },
    null,
  );
});

it.each([
  ["desktop", false],
  ["/app", true],
])(
  "explains a folder without a repository calmly on %s",
  async (_page, remote) => {
    readOnly = remote;
    list.mockResolvedValueOnce(null);
    const view = render(() => (
      <WorkerWorktrees spaceId="s" root="/projects" onOpen={vi.fn()} />
    ));
    await view.findByText(/need a Git repository.*shared folder/s);
    expect(view.queryByRole("alert")).toBeNull();
    expect(view.queryByRole("switch")).toBeNull();
    expect(view.queryByLabelText(/new worktree name/i)).toBeNull();
    expect(view.queryByText("No worktrees yet.")).toBeNull();
    expect(view.queryByText("Read only")).toBeNull();

    // The folder became a repository.
    list.mockResolvedValueOnce([]);
    fireEvent.click(view.getByRole("button", { name: "Reload" }));
    await view.findByText("No worktrees yet.");
    expect(view.queryByText(/need a Git repository/)).toBeNull();
    expect(view.getByRole("switch")).toBeTruthy();
  },
);
