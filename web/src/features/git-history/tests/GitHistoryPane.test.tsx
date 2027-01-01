import type {
  GitHistoryCursor,
  GitHistoryPage_Serialize,
  GitLogEntry,
} from "@/core/commands";
import type { PaneCapabilities } from "@/features/panes/paneRuntime";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { GitHistoryPane } from "../GitHistoryPane";

const commands = vi.hoisted(() => ({
  gitHistoryPage: vi.fn(),
  gitHistoryRemoteWeb: vi.fn(),
  gitCommitFiles: vi.fn(),
  gitWatch: vi.fn(),
  gitUnwatch: vi.fn(),
}));
const events = vi.hoisted(() => ({ listen: vi.fn() }));
const external = vi.hoisted(() => ({ openUrl: vi.fn() }));
vi.mock("@/core/commands", () => ({ commands }));
vi.mock("@tauri-apps/api/event", () => events);
vi.mock("@tauri-apps/plugin-opener", () => external);

const cursor: GitHistoryCursor = {
  head: "head",
  offset: 30,
  graph: { lanes: ["next"], maxLaneCount: 1 },
};
const commit = (index: number): GitLogEntry => ({
  sha: `sha-${index}`,
  shortSha: `hash${index}`,
  author: "Author",
  authorEmail: "author@example.com",
  timestampSecs: 1_701_200_000,
  parents: [],
  subject: `Commit subject ${index}`,
  filesChanged: 1,
  insertions: 1,
  deletions: 1,
});
const page = (
  commits: GitLogEntry[],
  nextCursor: GitHistoryCursor | null = null,
): GitHistoryPage_Serialize => ({
  commits,
  rows: commits.map(({ sha }) => ({
    sha,
    lane: 0,
    nodeColor: "#60a5fa",
    laneCount: 1,
    topEdges: [],
    bottomEdges: [],
  })),
  railWidth: 22,
  nextCursor,
});

beforeEach(() => {
  vi.resetAllMocks();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(128);
  events.listen.mockResolvedValue(vi.fn());
  commands.gitHistoryRemoteWeb.mockResolvedValue(null);
  commands.gitWatch.mockResolvedValue({
    watching: true,
    repo: "watch",
    truncated: false,
  });
  commands.gitUnwatch.mockResolvedValue(null);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("windows the graph and retries the Rust cursor as the list reaches the next page", async () => {
  commands.gitHistoryPage
    .mockResolvedValueOnce(
      page(
        Array.from({ length: 30 }, (_, index) => commit(index)),
        cursor,
      ),
    )
    .mockRejectedValueOnce("Could not read next page")
    .mockResolvedValueOnce(page([commit(30)]));
  const view = render(() => (
    <GitHistoryPane
      repoRoot="/repo"
      workspace={null}
      active
      onOpenFile={vi.fn()}
    />
  ));
  const first = (await view.findByText("Commit subject 0")).closest("button");
  expect(first?.querySelector("circle")?.getAttribute("fill")).toBe("#60a5fa");
  expect(view.queryByText("Commit subject 29")).toBeNull();
  expect(commands.gitHistoryPage).toHaveBeenCalledTimes(1);
  expect(commands.gitHistoryPage).toHaveBeenNthCalledWith(
    1,
    "/repo",
    30,
    null,
    null,
  );

  const viewport = view.getByLabelText("Git commits");
  viewport.scrollTop = 850;
  fireEvent.scroll(viewport);
  expect(await view.findByText("Could not read next page")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Retry" }));
  expect(await view.findByText("Commit subject 30")).toBeTruthy();
  expect(view.getByText("End of history")).toBeTruthy();
  expect(commands.gitHistoryPage.mock.calls.slice(1)).toEqual([
    ["/repo", 30, cursor, null],
    ["/repo", 30, cursor, null],
  ]);
});

it("filters from the shell and opens a selected commit's file with its original path", async () => {
  commands.gitHistoryPage.mockResolvedValue(page([commit(1), commit(2)]));
  commands.gitHistoryRemoteWeb.mockResolvedValue({
    host: "gitlab",
    baseUrl: "https://gitlab.com/group/project",
  });
  commands.gitCommitFiles
    .mockRejectedValueOnce("Unable to list files")
    .mockResolvedValueOnce([
      {
        path: "src/next.ts",
        originalPath: "src/old.ts",
        status: "R",
        statusLabel: "Renamed",
        added: 1,
        removed: 2,
        isBinary: false,
      },
    ]);
  external.openUrl.mockResolvedValue(null);
  const openFile = vi.fn();
  let search: PaneCapabilities["git-history"]["search"];
  const view = render(() => (
    <GitHistoryPane
      repoRoot="/repo"
      workspace={null}
      active
      onOpenFile={openFile}
      registerCapabilities={(capabilities) => {
        search = capabilities.search;
        return () => {
          search = undefined;
        };
      }}
    />
  ));
  await view.findByText("Commit subject 1");
  search?.setQuery("subject 2");
  flush();
  expect(view.queryByText("Commit subject 1")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: /Commit subject 2/ }));
  expect(
    await screen.findByRole("dialog", { name: "Commit details" }),
  ).toBeTruthy();
  expect(await screen.findByText("Unable to list files")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  const file = await screen.findByRole("button", { name: /next.ts/ });
  expect(commands.gitCommitFiles.mock.calls).toEqual([
    ["/repo", "sha-2", null],
    ["/repo", "sha-2", null],
  ]);
  fireEvent.click(screen.getByRole("button", { name: "View on GitLab" }));
  expect(external.openUrl).toHaveBeenCalledWith(
    "https://gitlab.com/group/project/-/commit/sha-2",
  );
  fireEvent.click(file);
  flush();
  expect(openFile).toHaveBeenCalledWith({
    kind: "gitCommitFile",
    repoRoot: "/repo",
    sha: "sha-2",
    shortSha: "hash2",
    subject: "Commit subject 2",
    path: "src/next.ts",
    originalPath: "src/old.ts",
  });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("ignores an earlier repository response and refreshes watched HEAD changes", async () => {
  let finishFirst!: (result: GitHistoryPage_Serialize) => void;
  commands.gitHistoryPage
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishFirst = resolve;
        }),
    )
    .mockResolvedValueOnce(page([commit(20)]))
    .mockResolvedValueOnce(page([commit(21)]));
  const [repo, setRepo] = createSignal("/old");
  const view = render(() => (
    <GitHistoryPane
      repoRoot={repo()}
      workspace={null}
      active
      onOpenFile={vi.fn()}
    />
  ));
  await waitFor(() =>
    expect(commands.gitHistoryPage).toHaveBeenCalledWith(
      "/old",
      30,
      null,
      null,
    ),
  );

  setRepo("/new");
  flush();
  expect(await view.findByText("Commit subject 20")).toBeTruthy();
  finishFirst(page([commit(19)]));
  await Promise.resolve();
  flush();
  expect(view.queryByText("Commit subject 19")).toBeNull();

  const event = events.listen.mock.lastCall?.[1];
  event({ payload: { repo: "watch", kinds: ["worktree"] } });
  expect(commands.gitHistoryPage).toHaveBeenCalledTimes(2);
  event({ payload: { repo: "watch", kinds: ["head"] } });
  expect(await view.findByText("Commit subject 21")).toBeTruthy();
  expect(commands.gitHistoryPage).toHaveBeenLastCalledWith(
    "/new",
    30,
    null,
    null,
  );
});

it("keeps its commits when the workspace sends the same tab again", async () => {
  commands.gitHistoryPage.mockResolvedValue(page([commit(1)]));
  const [tab, setTab] = createSignal({ repoRoot: "/repo" });
  const [active, setActive] = createSignal(true);
  const view = render(() => (
    <GitHistoryPane
      repoRoot={tab().repoRoot}
      workspace={null}
      active={active()}
      onOpenFile={vi.fn()}
    />
  ));
  await view.findByText("Commit subject 1");
  for (let turn = 0; turn < 5; turn++) {
    setTab({ repoRoot: "/repo" });
    flush();
    expect(view.getByText("Commit subject 1")).toBeTruthy();
    setActive(false);
    flush();
    setTab({ repoRoot: "/repo" });
    setActive(true);
    flush();
    expect(view.getByText("Commit subject 1")).toBeTruthy();
  }
  await new Promise((done) => setTimeout(done));
  expect(view.queryByText("Loading commits…")).toBeNull();
});

it("loads another repository after the first one was shown", async () => {
  commands.gitHistoryPage
    .mockResolvedValueOnce(page([commit(1)]))
    .mockResolvedValueOnce(page([commit(2)]));
  const [repo, setRepo] = createSignal("/one");
  const view = render(() => (
    <GitHistoryPane
      repoRoot={repo()}
      workspace={null}
      active
      onOpenFile={vi.fn()}
    />
  ));
  await view.findByText("Commit subject 1");
  setRepo("/two");
  flush();
  expect(view.queryByText("Commit subject 1")).toBeNull();
  expect(await view.findByText("Commit subject 2")).toBeTruthy();
});

it("gives the subject its own line when the pane is narrow", async () => {
  let resize!: (entries: { contentRect: { width: number } }[]) => void;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: typeof resize) {
        resize ??= callback;
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  commands.gitHistoryPage.mockResolvedValue(page([commit(1)]));
  const view = render(() => (
    <GitHistoryPane
      repoRoot="/repo"
      workspace={null}
      active
      onOpenFile={vi.fn()}
    />
  ));
  const row = () => view.getByText("Commit subject 1").closest("button");
  await view.findByText("Commit subject 1");
  expect(row()?.style.gridTemplateColumns).not.toBe("");
  resize([{ contentRect: { width: 360 } }]);
  flush();
  expect(row()?.style.gridTemplateColumns).toBe("");
  expect(row()?.textContent).toContain("hash1");
  expect(row()?.textContent).toMatch(/2023|Nov/);
});
