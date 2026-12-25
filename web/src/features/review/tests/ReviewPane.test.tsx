import type {
  FilePatch_Serialize,
  ReviewPage_Serialize,
  TurnView_Serialize,
  UndoOutcome_Serialize,
} from "@/core/commands";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ReviewAgent } from "../model";
import { selectReviewPull } from "../pullSelection";
import { kept, ReviewPane } from "../ReviewPane";

const commands = vi.hoisted(() => ({
  reviewPage: vi.fn(),
  reviewFollow: vi.fn(),
  reviewFiles: vi.fn(),
  reviewMarkReviewed: vi.fn(),
  reviewUndo: vi.fn(),
  reviewRestorePreview: vi.fn(),
  reviewRestore: vi.fn(),
  githubItem: vi.fn(),
  githubFiles: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands }));

const turn: TurnView_Serialize = {
  id: 5,
  agent: "claude",
  pane: 7,
  startedAt: Date.now(),
  endedAt: Date.now(),
  running: false,
  openEnded: false,
  files: 2,
  others: [],
};
const claude: ReviewAgent = {
  tabId: 3,
  pane: 7,
  title: "work",
  status: "idle",
  provider: "claude",
};
const file = (path: string) => ({
  path,
  oldPath: null,
  status: "modified" as const,
  added: 1,
  removed: 1,
  binary: false,
  submodule: false,
  symlink: false,
  approximate: false,
  conflict: false,
});
const result = (
  turns: Partial<ReviewPage_Serialize["turns"]> = {},
  page: Partial<ReviewPage_Serialize["page"]> = {},
): ReviewPage_Serialize => ({
  page: {
    root: "/repo",
    scope: { kind: "turn", id: 5 },
    branch: "main",
    from: "f1",
    to: "t1",
    live: false,
    base: null,
    since: null,
    reviewedAt: null,
    reviewedOn: null,
    files: [file("src/a.ts"), file("b.ts")],
    truncated: false,
    leftOut: [],
    ...page,
  },
  turns: {
    following: true,
    off: false,
    turns: [turn],
    gaveUp: null,
    lastUndo: null,
    ...turns,
  },
});
const patch = (path: string): FilePatch_Serialize => ({
  path,
  truncated: false,
  hunks: [
    {
      id: "h1",
      header: "@@ -1 +1 @@",
      oldStart: 1,
      oldLines: 1,
      newStart: 1,
      newLines: 1,
      added: 1,
      removed: 1,
      lines: [
        {
          kind: "remove",
          text: "old",
          oldLine: 1,
          newLine: null,
          noNewline: false,
        },
        {
          kind: "add",
          text: "new",
          oldLine: null,
          newLine: 1,
          noNewline: false,
        },
      ],
    },
  ],
});
const outcome = (
  change: Partial<UndoOutcome_Serialize>,
): UndoOutcome_Serialize => ({
  done: true,
  refusal: null,
  paths: ["src/a.ts"],
  skipped: [],
  undo: 9,
  stagedKept: false,
  ...change,
});

beforeEach(() => {
  kept.clear();
  vi.resetAllMocks();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(400);
  commands.reviewPage.mockResolvedValue(result());
  commands.reviewFollow.mockResolvedValue(null);
  commands.reviewFiles.mockImplementation(async (_r, _f, _t, [{ path }]) => [
    patch(path),
  ]);
});
afterEach(() => {
  cleanup();
  selectReviewPull(undefined);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function open(insert = vi.fn(async () => true)) {
  const [agents, setAgents] = createSignal([claude]);
  const [visible, setVisible] = createSignal(true);
  render(() => (
    <ReviewPane
      repoRoot="/repo"
      workspace={null}
      visible={visible()}
      agents={agents()}
      insert={insert}
    />
  ));
  return { insert, setAgents, setVisible };
}
const write = async (text: string) => {
  fireEvent.click(
    await screen.findByRole("button", { name: "Comment on line 1" }),
  );
  fireEvent.input(await screen.findByRole("textbox", { name: "Comment" }), {
    target: { value: text },
  });
  flush();
};

it("starts keeping turns on the first look, and says so", async () => {
  commands.reviewPage.mockResolvedValueOnce(
    result({ following: false, turns: [] }, { scope: { kind: "new" } }),
  );
  open();
  expect(await screen.findByText(/From now on Tyller keeps/)).toBeTruthy();
  expect(commands.reviewFollow).toHaveBeenCalledExactlyOnceWith(
    "/repo",
    true,
    null,
  );
});

it("does not start again where the person switched it off", async () => {
  commands.reviewPage.mockResolvedValue(
    result({ following: false, off: true, turns: [] }),
  );
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Keep them" }));
  expect(commands.reviewFollow).toHaveBeenCalledTimes(1);
});

it("loads one file at a time", async () => {
  open();
  await screen.findByText("new");
  expect(commands.reviewFiles).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole("option", { name: /b\.ts/ }));
  await waitFor(() => expect(commands.reviewFiles).toHaveBeenCalledTimes(2));
  expect(commands.reviewFiles.mock.calls[1]?.[3]).toEqual([
    { path: "b.ts", oldPath: null },
  ]);
});

it("puts a comment into the agent of the turn and keeps it when that fails", async () => {
  const insert = vi.fn(async () => false);
  open(insert);
  await write("why?");
  fireEvent.click(screen.getByRole("button", { name: "Put into Claude Code" }));
  await waitFor(() => expect(insert).toHaveBeenCalledTimes(1));
  expect(insert.mock.calls[0]?.slice(0, 2)).toEqual([
    claude,
    "src/a.ts:1\n> new\nwhy?",
  ]);
  expect(
    screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Comment" }).value,
  ).toBe("why?");
  insert.mockResolvedValue(true);
  await waitFor(() =>
    expect(
      screen.getByRole<HTMLButtonElement>("button", {
        name: "Put into Claude Code",
      }).disabled,
    ).toBe(false),
  );
  fireEvent.click(screen.getByRole("button", { name: "Put into Claude Code" }));
  await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
});

it("offers only a copy while the agent asks, and says no at the last moment", async () => {
  let may: (() => boolean) | undefined;
  const { setAgents } = open(
    vi.fn(async (...args: unknown[]) => {
      may = args[2] as () => boolean;
      return false;
    }),
  );
  await write("why?");
  fireEvent.click(screen.getByRole("button", { name: "Put into Claude Code" }));
  await waitFor(() => expect(may?.()).toBe(true));
  setAgents([{ ...claude, status: "needs-approval" }]);
  flush();
  expect(may?.()).toBe(false);
  expect(
    screen.queryByRole("button", { name: "Put into Claude Code" }),
  ).toBeNull();
  expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
  expect(screen.getByText(/is asking you something/)).toBeTruthy();
});

it("undoes a piece and brings it back", async () => {
  commands.reviewUndo.mockResolvedValue(outcome({}));
  commands.reviewRestore.mockResolvedValue(outcome({ undo: 10 }));
  open();
  await screen.findByText("new");
  fireEvent.click(screen.getByTitle("Undo this piece"));
  expect(await screen.findByText("Undone in src/a.ts.")).toBeTruthy();
  expect(commands.reviewUndo.mock.calls[0]?.[1]).toEqual({
    from: "f1",
    to: "t1",
    path: "src/a.ts",
    oldPath: null,
    hunk: "h1",
  });
  expect(screen.getByText("Undone")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
  await waitFor(() =>
    expect(commands.reviewRestore).toHaveBeenCalledWith(
      "/repo",
      { kind: "undo", id: 9 },
      null,
      null,
    ),
  );
  await waitFor(() => expect(screen.queryByText("Undone")).toBeNull());
});

it("lists the files before going back and hands the shown state over", async () => {
  commands.reviewRestorePreview.mockResolvedValue({
    tree: "seen",
    changes: [{ path: "src/a.ts", status: "added" }],
    total: 1,
    skipped: [],
    headMoved: false,
    unseen: ["freebuff"],
    refusal: null,
  });
  commands.reviewRestore.mockResolvedValue(outcome({}));
  open();
  fireEvent.click(
    await screen.findByRole("button", { name: "Go back…" }),
  );
  expect(await screen.findByText("comes back")).toBeTruthy();
  expect(screen.getByText(/Freebuff is also open here/)).toBeTruthy();
  expect(commands.reviewRestore).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Go back (1 file)" }));
  await waitFor(() =>
    expect(commands.reviewRestore).toHaveBeenCalledWith(
      "/repo",
      { kind: "beforeTurn", id: 5 },
      "seen",
      null,
    ),
  );
  expect(await screen.findByText(/Went back to before the turn/)).toBeTruthy();
});

it("does not go back while an agent works there", async () => {
  commands.reviewRestorePreview.mockResolvedValue({
    tree: "seen",
    changes: [{ path: "src/a.ts", status: "modified" }],
    total: 1,
    skipped: [],
    headMoved: false,
    unseen: [],
    refusal: { kind: "agentsWorking", names: ["codex"] },
  });
  open();
  fireEvent.click(
    await screen.findByRole("button", { name: "Go back…" }),
  );
  expect(await screen.findByText(/Codex is still working/)).toBeTruthy();
  expect(
    screen.getByRole<HTMLButtonElement>("button", { name: "Go back" }).disabled,
  ).toBe(true);
});

it("moves nothing while a comment is being written", async () => {
  const { setVisible } = open();
  await write("a thought");
  const before = commands.reviewPage.mock.calls.length;
  setVisible(false);
  flush();
  setVisible(true);
  flush();
  expect(
    await screen.findByText("There may be newer changes."),
  ).toBeTruthy();
  expect(commands.reviewPage).toHaveBeenCalledTimes(before);
  fireEvent.click(screen.getByRole("button", { name: "Show" }));
  await waitFor(() =>
    expect(commands.reviewPage).toHaveBeenCalledTimes(before + 1),
  );
});

it("keeps a comment when the pane is built again", async () => {
  open();
  await write("a thought");
  cleanup();
  open();
  expect(
    (
      await screen.findByRole<HTMLTextAreaElement>("textbox", {
        name: "Comment",
      })
    ).value,
  ).toBe("a thought");
  expect(await screen.findByText("new")).toBeTruthy();
});

it("shows a pull request of this repository and goes back to the local changes", async () => {
  const repo = { host: "github.com", owner: "ada", name: "harbor" };
  commands.githubItem.mockResolvedValue({
    repo,
    number: 3,
    title: "Carts get lost",
    url: "https://github.com/ada/harbor/issues/3",
    state: "open",
    author: "grace",
    body: "",
    createdAt: new Date().toISOString(),
    pull: null,
    comments: [],
    earlier: 0,
  });
  open();
  await screen.findByRole("option", { name: /a\.ts/ });
  selectReviewPull({ folder: "/other", repo, number: 3 });
  flush();
  expect(screen.queryByText("Review · #3")).toBeNull();
  selectReviewPull({ folder: "/repo", repo, number: 3 });
  flush();
  await screen.findByRole("heading", { name: "Carts get lost" });
  expect(screen.queryByRole("option", { name: /a\.ts/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Local changes" }));
  await screen.findByRole("option", { name: /a\.ts/ });
});
