import {
  commands,
  type TaskCreated_Serialize,
  type TaskRecord_Serialize,
} from "@/core/commands";
import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import WorkerWorktrees from "../WorkerWorktrees";

vi.mock("@/core/commands", () => ({
  commands: { taskWorktreeList: vi.fn(), taskWorktreeCreate: vi.fn() },
}));

const list = vi.mocked(commands.taskWorktreeList);
const create = vi.mocked(commands.taskWorktreeCreate);

afterEach(cleanup);
beforeEach(() => {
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

function setup(records: TaskRecord_Serialize[], onOpen = vi.fn()) {
  list.mockResolvedValueOnce(records);
  const view = render(() => <WorkerWorktrees root="/repo" onOpen={onOpen} />);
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
  expect(list).toHaveBeenCalledWith("/repo", null);
  expect(onOpen).not.toHaveBeenCalled();
  expect(view.getByText("dirty")).toBeTruthy();
  fireEvent.click(view.getByText("Open workspace"));
  expect(onOpen).toHaveBeenCalledWith("/repo/.tyller/worktrees/dirty");
});

it("creates from current HEAD without running the setup script and reports conflicts", async () => {
  const record = task({
    id: "new",
    name: "feature-x",
    branch: "task/feature-x",
  });
  const { view, onOpen } = setup([]);
  await view.findByText("No worktrees yet.");
  list.mockResolvedValueOnce([record]);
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
  list.mockResolvedValueOnce([dirty, second]);
  fireEvent.click(view.getByText("Reload"));
  await view.findByText("task/second");
  expect(view.getByText("task/dirty")).toBeTruthy();
});

it("keeps listed worktrees when a reload fails", async () => {
  const dirty = task({ id: "dirty", name: "dirty", branch: "task/dirty" });
  const { view } = setup([dirty]);
  await view.findByText("task/dirty");
  list.mockRejectedValueOnce("git unavailable");
  fireEvent.click(view.getByText("Reload"));
  const alert = await view.findByRole("alert");
  expect(alert.textContent).toContain("git unavailable");
  expect(view.getByText("task/dirty")).toBeTruthy();
});

it("reloads the list when the workspace root changes", async () => {
  const [root, setRoot] = createSignal("/repo");
  list.mockResolvedValueOnce([task({ branch: "task/one" })]);
  const view = render(() => <WorkerWorktrees root={root()} onOpen={vi.fn()} />);
  flush();
  await view.findByText("task/one");
  list.mockResolvedValueOnce([
    task({ id: "two", name: "two", branch: "task/two" }),
  ]);
  setRoot("/other");
  flush();
  await view.findByText("task/two");
  expect(list).toHaveBeenLastCalledWith("/other", null);
});
