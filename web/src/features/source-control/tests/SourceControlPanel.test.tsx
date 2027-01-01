import {
  commands,
  type GitChangedFile_Serialize,
  type GitFileDiff_Serialize,
  type ScmSummary_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { onFileRefresh, onRepositoryChanged } from "@/core/gitChanges";
import { SourceControlPanel } from "@/features/source-control/SourceControlPanel";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { createSignal, createStore, flush, untrack } from "solid-js";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";

const { topic } = vi.hoisted(() => ({ topic: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: vi.fn(async () => undefined),
}));
vi.mock("@/core/state", () => ({
  useTopic: topic,
  useStateStreamToken: () => () => "session",
}));

const summary: ScmSummary_Serialize = {
  repoRoot: "/repo",
  branch: "main",
  upstream: "origin/main",
  ahead: 0,
  behind: 0,
  isDetached: false,
  isLoading: false,
  truncated: false,
  changedCount: 1,
  stagedCount: 0,
  unstagedCount: 1,
  localError: null,
  lastRemoteError: null,
};
const file: GitChangedFile_Serialize = {
  path: "src/file.ts",
  originalPath: null,
  indexStatus: " ",
  worktreeStatus: "M",
  staged: false,
  unstaged: true,
  untracked: false,
  statusLabel: "Modified",
};
const topics = {
  repoId: "1",
  repoRoot: summary.repoRoot,
  summaryTopic: "scm.summary.1",
  filesTopic: "scm.files.1",
};
const diff: GitFileDiff_Serialize = {
  path: file.path,
  oldPath: null,
  status: "modified",
  unchanged: false,
  binary: false,
  submodule: false,
  symlink: false,
  added: 1,
  removed: 0,
  hunks: [
    {
      id: "hunk-id",
      header: "@@ -1 +1,2 @@",
      oldStart: 1,
      oldLines: 1,
      newStart: 1,
      newLines: 2,
      lines: [
        {
          kind: "add",
          text: "changed",
          oldLine: null,
          newLine: 2,
          noNewline: false,
        },
      ],
      added: 1,
      removed: 0,
    },
  ],
  fingerprint: "diff-fingerprint",
  truncated: false,
  contents: null,
  contentsOmitted: "disabled",
  from: { kind: "index" },
  to: { kind: "worktree" },
};

beforeEach(() => {
  vi.spyOn(commands, "gitLog").mockResolvedValue([]);
  vi.spyOn(commands, "gitWorktreeList").mockResolvedValue([]);
  vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(160);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function panel(
  next: Partial<ScmSummary_Serialize> = {},
  currentFile = file,
  workspace: WorkspaceEnv | null = null,
) {
  const [model, setModel] = createStore({
    summary: { value: { ...summary, ...next } },
    files: { value: { [currentFile.path]: currentFile } },
  });
  topic.mockImplementation((name) =>
    untrack(() => (name === topics.summaryTopic ? model.summary : model.files)),
  );
  const openDiff = vi.fn();
  const openFile = vi.fn();
  const [visible, setVisible] = createSignal(true);
  const [repo, setRepo] = createSignal<typeof topics>();
  setRepo(topics);
  flush();
  const ui = render(() => (
    <SourceControlPanel
      topics={repo()}
      visible={visible()}
      workspace={workspace}
      onOpenFile={openFile}
      onOpenDiff={openDiff}
    />
  ));
  flush();
  return { ...ui, openDiff, openFile, setModel, setVisible, setRepo };
}

async function settle() {
  await Promise.resolve();
  await Promise.resolve();
  flush();
}

it("uses topic changes to update rows and opens the matching staged or unstaged diff", async () => {
  const stage = vi.spyOn(commands, "gitStage").mockResolvedValue(null);
  const unstage = vi
    .spyOn(commands, "gitUnstage")
    .mockRejectedValue("index locked");
  const ui = panel();
  fireEvent.click(
    ui.getByRole("button", { name: "Open diff for src/file.ts" }),
  );
  expect(ui.openDiff).toHaveBeenLastCalledWith(
    expect.objectContaining({ mode: "-", path: file.path }),
  );
  fireEvent.click(ui.getByRole("checkbox", { name: "Stage src/file.ts" }));
  expect(stage).toHaveBeenCalledWith("/repo", [file.path], null);
  await settle();

  ui.setModel((draft) => {
    draft.files.value[file.path] = { ...file, staged: true, unstaged: false };
    draft.summary.value.stagedCount = 1;
  });
  flush();

  fireEvent.click(
    ui.getByRole("button", { name: "Open diff for src/file.ts" }),
  );
  expect(ui.openDiff).toHaveBeenLastCalledWith(
    expect.objectContaining({ mode: "+", path: file.path }),
  );
  fireEvent.click(ui.getByRole("checkbox", { name: "Unstage src/file.ts" }));
  expect(unstage).toHaveBeenCalledWith("/repo", [file.path], null);
  await settle();
  expect(ui.getByRole("alert").textContent).toBe("index locked");
});

it("reads the commits again after a commit elsewhere on an unpublished branch", async () => {
  const log = vi.spyOn(commands, "gitLog").mockResolvedValue([]);
  const ui = panel({ upstream: null });
  await settle();
  log.mockClear();

  ui.setModel((draft) => {
    draft.summary.value.changedCount = 0;
  });
  flush();

  expect(log).toHaveBeenCalledTimes(1);
});

it("keeps commit entry manual without AI generation controls", async () => {
  const ui = panel();
  expect(
    ui.queryByRole("button", { name: "Generate commit message" }),
  ).toBeNull();
  expect(
    ui.queryByRole("group", { name: "Generate commit message" }),
  ).toBeNull();
  const commitButton = ui.getByRole<HTMLButtonElement>("button", {
    name: "Commit",
  });
  expect(commitButton.disabled).toBe(true);
  const commitTip = ui.getByRole("group", {
    name: "Stage changes to enable commit.",
  });
  fireEvent.pointerEnter(commitTip, { pointerType: "mouse" });
  expect((await screen.findByRole("tooltip")).textContent).toBe(
    "Stage changes to enable commit.",
  );
  fireEvent.pointerLeave(commitTip, { pointerType: "mouse" });
  await waitFor(() => expect(screen.queryByRole("tooltip")).toBeNull());

  ui.setModel((draft) => {
    draft.summary.value.stagedCount = 1;
  });
  flush();
  const message = ui.getByRole<HTMLTextAreaElement>("textbox", {
    name: "Commit message",
  });
  fireEvent.input(message, { target: { value: "Manual message" } });
  flush();
  fireEvent.keyDown(message, { key: "g", ctrlKey: true });
  flush();
  expect(message.value).toBe("Manual message");
});

it("confirms file discard and preserves the draft on a failed commit", async () => {
  const discard = vi.spyOn(commands, "gitDiscard").mockResolvedValue(null);
  const commit = vi
    .spyOn(commands, "gitCommit")
    .mockRejectedValueOnce("pre-commit failed")
    .mockResolvedValueOnce({ commitSha: "123456789", summary: "Updated" });
  const ui = panel({ stagedCount: 1 }, { ...file, untracked: true });
  fireEvent.click(ui.getByRole("button", { name: `Discard ${file.path}` }));
  flush();
  expect(discard).not.toHaveBeenCalled();
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  expect(discard).toHaveBeenCalledWith(
    "/repo",
    [{ path: file.path, untracked: true }],
    null,
  );
  await settle();

  const message = ui.getByRole<HTMLTextAreaElement>("textbox", {
    name: "Commit message",
  });
  fireEvent.input(message, { target: { value: "Updated" } });
  flush();
  fireEvent.keyDown(message, { key: "Enter", ctrlKey: true });
  expect(commit).toHaveBeenLastCalledWith("/repo", "Updated", null);
  await settle();
  expect(message.value).toBe("Updated");
  expect(ui.getByRole("alert").textContent).toBe("pre-commit failed");

  fireEvent.input(message, { target: { value: "" } });
  fireEvent.click(ui.getByRole("checkbox", { name: "Amend last commit" }));
  flush();
  fireEvent.click(ui.getByRole("button", { name: "Amend" }));
  expect(commit).toHaveBeenLastCalledWith("/repo", { amend: "" }, null);
  await settle();
  expect(ui.getByText("Amended 1234567 Updated")).toBeTruthy();
});

it("reports remote progress and failures and checks out a selected branch", async () => {
  let finishFetch!: (value: null) => void;
  const fetch = vi.spyOn(commands, "gitFetch").mockImplementation(
    () =>
      new Promise((resolve) => {
        finishFetch = resolve;
      }),
  );
  const pull = vi
    .spyOn(commands, "gitPullFfOnly")
    .mockRejectedValue("cannot fast-forward");
  const push = vi
    .spyOn(commands, "gitPush")
    .mockResolvedValue({ remote: "origin", branch: "main", pushed: true });
  vi.spyOn(commands, "gitListBranches").mockResolvedValue({
    branches: [
      {
        name: "feature",
        kind: "local",
        worktreePath: null,
        isHead: false,
        isDetached: false,
      },
    ],
  });
  const checkout = vi
    .spyOn(commands, "gitCheckoutBranch")
    .mockResolvedValue(null);
  const ui = panel({ behind: 1 });
  const pullButton = ui.getByRole<HTMLButtonElement>("button", {
    name: "Pull (fast-forward)",
  });
  pullButton.focus();
  expect((await screen.findByRole("tooltip")).textContent).toBe(
    "Pull 1 commit (fast-forward)",
  );
  const pushButton = ui.getByRole<HTMLButtonElement>("button", {
    name: "Push",
  });
  expect(pushButton.disabled).toBe(true);
  const pushTip = ui.getByRole("group", {
    name: "Pull remote changes before pushing local commits.",
  });
  pushTip.focus();
  await waitFor(() =>
    expect(screen.getByRole("tooltip").textContent).toBe(
      "Pull remote changes before pushing local commits.",
    ),
  );
  fireEvent.keyDown(pushTip, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("tooltip")).toBeNull());
  fireEvent.click(ui.getByRole("button", { name: "Fetch from remote" }));
  flush();
  expect(fetch).toHaveBeenCalledWith("/repo", null);
  expect(ui.getByText("Fetching…")).toBeTruthy();
  finishFetch(null);
  await settle();
  expect(ui.getByText("Fetch completed")).toBeTruthy();

  fireEvent.click(ui.getByRole("button", { name: "Pull (fast-forward)" }));
  expect(pull).toHaveBeenCalledWith("/repo", null);
  await settle();
  expect(ui.getByRole("alert").textContent).toBe("cannot fast-forward");

  ui.setModel((draft) => {
    draft.summary.value.behind = 0;
    draft.summary.value.ahead = 1;
  });
  flush();
  fireEvent.click(ui.getByRole("button", { name: "Push" }));
  await settle();
  expect(push).toHaveBeenCalledWith("/repo", null, null);
  expect(ui.getByText("Pushed to origin/main")).toBeTruthy();

  fireEvent.click(ui.getByRole("button", { name: "Switch branch" }));
  await settle();
  fireEvent.click(await screen.findByRole("button", { name: "feature" }));
  await settle();
  expect(checkout).toHaveBeenCalledWith("/repo", "feature", null);
  expect(ui.getByText("Checked out feature")).toBeTruthy();
});

it("sends Rust hunk IDs and scopes, shows refusal, and confirms hunk discard", async () => {
  const discarded = vi.fn();
  onTestFinished(onFileRefresh(discarded));
  const load = vi.spyOn(commands, "gitDiffFile").mockResolvedValue(diff);
  const apply = vi
    .spyOn(commands, "gitApplyHunks")
    .mockResolvedValueOnce({
      applied: false,
      refusal: {
        code: "staleHunks",
        message: "Hunk changed",
        hunkIds: ["hunk-id"],
      },
    })
    .mockResolvedValueOnce({ applied: true, refusal: null });
  const ui = panel();
  fireEvent.click(ui.getByRole("button", { name: "Actions for src/file.ts" }));
  flush();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Manage Unstaged Hunks…" }),
  );
  await settle();
  expect(load).toHaveBeenCalledWith(
    "/repo",
    { kind: "unstaged" },
    file.path,
    null,
    false,
    null,
  );

  const base = {
    scope: { kind: "unstaged" },
    path: file.path,
    oldPath: null,
    selection: { kind: "hunks", items: [{ id: "hunk-id" }] },
  };
  fireEvent.click(await screen.findByRole("button", { name: "Stage Hunk" }));
  await settle();
  expect(apply).toHaveBeenLastCalledWith(
    "/repo",
    { ...base, mode: "stage" },
    null,
  );
  expect(screen.getByRole("alert").textContent).toBe("Hunk changed");

  const discardHunk = screen.getByRole<HTMLButtonElement>("button", {
    name: "Discard Hunk",
  });
  await vi.waitFor(() => expect(discardHunk.disabled).toBe(false));
  fireEvent.click(discardHunk);
  flush();
  expect(apply).toHaveBeenCalledTimes(1);
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await settle();
  expect(apply).toHaveBeenLastCalledWith(
    "/repo",
    { ...base, mode: "revert" },
    null,
  );
  expect(screen.getByText("Hunk discarded.")).toBeTruthy();
  expect(discarded).toHaveBeenCalledExactlyOnceWith(
    null,
    new Set(["/repo/src/file.ts"]),
  );
});

it("unstages a single hunk from the index without exposing a worktree discard action", async () => {
  const load = vi.spyOn(commands, "gitDiffFile").mockResolvedValue(diff);
  const apply = vi
    .spyOn(commands, "gitApplyHunks")
    .mockResolvedValue({ applied: true, refusal: null });
  const ui = panel(
    { stagedCount: 1 },
    { ...file, staged: true, unstaged: false },
  );
  fireEvent.click(ui.getByRole("button", { name: "Actions for src/file.ts" }));
  flush();
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Manage Staged Hunks…" }),
  );
  await settle();
  expect(load).toHaveBeenCalledWith(
    "/repo",
    { kind: "staged" },
    file.path,
    null,
    false,
    null,
  );
  const unstage = await screen.findByRole("button", { name: "Unstage Hunk" });
  expect(screen.queryByRole("button", { name: "Discard Hunk" })).toBeNull();
  fireEvent.click(unstage);
  await settle();
  expect(apply).toHaveBeenCalledWith(
    "/repo",
    {
      scope: { kind: "staged" },
      path: file.path,
      oldPath: null,
      mode: "unstage",
      selection: { kind: "hunks", items: [{ id: "hunk-id" }] },
    },
    null,
  );
  expect(screen.getByText("Hunk unstaged.")).toBeTruthy();
});

it("retains the current repository draft and selection through opening a diff and hiding the panel", async () => {
  let finishCommit!: (result: { commitSha: string; summary: string }) => void;
  const commit = vi.spyOn(commands, "gitCommit").mockImplementation(
    () =>
      new Promise((resolve) => {
        finishCommit = resolve;
      }),
  );
  const ui = panel({ stagedCount: 1 });
  const draft = () =>
    ui.getByRole<HTMLTextAreaElement>("textbox", { name: "Commit message" });
  fireEvent.input(draft(), { target: { value: "Keep this draft" } });
  flush();
  fireEvent.click(
    ui.getByRole("button", { name: "Open diff for src/file.ts" }),
  );
  flush();
  expect(draft().value).toBe("Keep this draft");
  expect(ui.getByRole("option").getAttribute("aria-selected")).toBe("true");

  ui.setVisible(false);
  ui.setRepo(undefined);
  flush();
  expect(ui.queryByRole("textbox")).toBeNull();
  ui.setRepo({ ...topics });
  ui.setVisible(true);
  flush();
  expect(draft().value).toBe("Keep this draft");
  expect(ui.getByRole("option").getAttribute("aria-selected")).toBe("true");

  fireEvent.click(ui.getByRole("button", { name: "Commit" }));
  ui.setVisible(false);
  flush();
  finishCommit({ commitSha: "12345678", summary: "Keep this draft" });
  await settle();
  ui.setVisible(true);
  flush();
  expect(commit).toHaveBeenCalledOnce();
  expect(draft().value).toBe("");
});

it.each([
  ["a completed discard", null],
  ["a failed clean after restore", "Cannot remove untracked.txt"],
] as const)(
  "refreshes only the requested worktree files after %s",
  async (_, failure) => {
    const discarded = vi.fn();
    onTestFinished(onFileRefresh(discarded));
    const discard = vi.spyOn(commands, "gitDiscard").mockResolvedValue(null);
    if (failure) discard.mockRejectedValueOnce(failure);
    const ui = panel();
    ui.setModel((draft) => {
      draft.files.value["untracked.txt"] = {
        ...file,
        path: "untracked.txt",
        untracked: true,
      };
      draft.files.value["staged.ts"] = {
        ...file,
        path: "staged.ts",
        staged: true,
        unstaged: false,
      };
    });
    flush();
    fireEvent.click(
      ui.getByRole("button", { name: "Discard all unstaged changes" }),
    );
    flush();
    expect(discard).not.toHaveBeenCalled();
    expect(
      await screen.findByText(
        "Discard unstaged changes in 2 files? This cannot be undone.",
      ),
    ).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
    await settle();
    expect(discard).toHaveBeenCalledWith(
      "/repo",
      [
        { path: file.path, untracked: false },
        { path: "untracked.txt", untracked: true },
      ],
      null,
    );
    if (failure) expect(ui.getByRole("alert").textContent).toBe(failure);
    expect(discarded).toHaveBeenCalledExactlyOnceWith(
      null,
      new Set(["/repo/src/file.ts", "/repo/untracked.txt"]),
    );
  },
);

it("keeps Discard in the one menu of a row on touch", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(pointer: coarse)",
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  onTestFinished(() => void vi.unstubAllGlobals());
  const ui = panel();
  expect(
    ui.queryByRole("button", { name: `Discard ${file.path}` }),
  ).toBeNull();
  fireEvent.click(ui.getByRole("button", { name: `Actions for ${file.path}` }));
  flush();
  expect(
    await screen.findByRole("menuitem", { name: "Discard Changes" }),
  ).toBeTruthy();
});

it("rechecks a collapsed untracked directory when clean stops partway through it", async () => {
  const refresh = vi.fn();
  onTestFinished(onFileRefresh(refresh));
  vi.spyOn(commands, "gitDiscard").mockRejectedValueOnce("file locked");
  const ui = panel({}, { ...file, path: "generated/", untracked: true });
  fireEvent.click(ui.getByRole("button", { name: "Discard generated/" }));
  flush();
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await settle();
  expect(ui.getByRole("alert").textContent).toBe("file locked");
  expect(refresh).toHaveBeenCalledExactlyOnceWith(
    null,
    new Set(["/repo/generated/"]),
  );
});

it("does not invalidate open files when Git rejects a single file discard", async () => {
  const discarded = vi.fn();
  onTestFinished(onFileRefresh(discarded));
  vi.spyOn(commands, "gitDiscard").mockRejectedValueOnce("index locked");
  const ui = panel();
  fireEvent.click(ui.getByRole("button", { name: `Discard ${file.path}` }));
  flush();
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await settle();
  expect(ui.getByRole("alert").textContent).toBe("index locked");
  expect(discarded).not.toHaveBeenCalled();
});

it("preserves literal POSIX backslashes when opening a file from its context menu", async () => {
  const path = "src/literal\\name.ts";
  const ui = panel({}, { ...file, path });
  const trigger = ui.getByRole("button", { name: `Actions for ${path}` });
  trigger.focus();
  fireEvent.keyDown(trigger, { key: "ArrowUp" });
  const destructive = await screen.findByRole("menuitem", {
    name: "Discard Changes",
  });
  expect(destructive.dataset.variant).toBe("destructive");
  expect(screen.getAllByRole("separator").length).toBeGreaterThan(1);
  fireEvent.keyDown(document.activeElement ?? destructive, { key: "Escape" });
  expect(document.activeElement).toBe(trigger);
  fireEvent.click(trigger);
  fireEvent.click(await screen.findByRole("menuitem", { name: "Open File" }));
  expect(ui.openFile).toHaveBeenCalledWith(`/repo/${path}`);
});

it("passes a host UNC path to the native opener for WSL reveal", async () => {
  const ui = panel({}, file, { kind: "wsl", distro: "Ubuntu" });
  fireEvent.click(ui.getByRole("button", { name: `Actions for ${file.path}` }));
  flush();
  fireEvent.click(await screen.findByRole("menuitem", { name: /^Reveal in / }));
  expect(revealItemInDir).toHaveBeenCalledWith(
    `//wsl.localhost/Ubuntu/repo/${file.path}`,
  );
});

it.each([
  ["Copy Relative Path", file.path],
  ["Copy Absolute Path", `/repo/${file.path}`],
])("copies with the browser's own copy: %s", async (name, text) => {
  // jsdom has no navigator.clipboard, like a page over plain HTTP.
  const setData = vi.fn();
  Object.defineProperty(document, "execCommand", {
    configurable: true,
    value: () => {
      const event = new Event("copy", { cancelable: true });
      Object.assign(event, { clipboardData: { setData } });
      document.dispatchEvent(event);
      return true;
    },
  });
  const ui = panel();
  const choose = async () => {
    fireEvent.click(
      ui.getByRole("button", { name: `Actions for ${file.path}` }),
    );
    flush();
    fireEvent.click(await screen.findByRole("menuitem", { name }));
  };
  await choose();
  expect(setData).toHaveBeenCalledExactlyOnceWith("text/plain", text);
  Reflect.deleteProperty(document, "execCommand");
  await choose();
  expect(await ui.findByText(/Clipboard is unavailable/)).toBeTruthy();
});

it("keeps running actions and timed feedback scoped to their repository", async () => {
  vi.useFakeTimers();
  try {
    let finish!: (value: null) => void;
    const fetch = vi.spyOn(commands, "gitFetch").mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const ui = panel();
    fireEvent.click(ui.getByRole("button", { name: "Fetch from remote" }));
    flush();
    expect(ui.getByText("Fetching…")).toBeTruthy();
    ui.setRepo({ ...topics, repoId: "2", repoRoot: "/other" });
    flush();
    expect(ui.queryByText("Fetching…")).toBeNull();
    expect(
      ui.getByRole<HTMLButtonElement>("button", { name: "Fetch from remote" })
        .disabled,
    ).toBe(false);

    ui.setRepo({ ...topics });
    flush();
    expect(ui.getByText("Fetching…")).toBeTruthy();
    fireEvent.click(ui.getByRole("button", { name: "Fetch from remote" }));
    expect(fetch).toHaveBeenCalledOnce();
    ui.setRepo({ ...topics, repoId: "2", repoRoot: "/other" });
    flush();
    finish(null);
    await settle();
    expect(ui.queryByText("Fetch completed")).toBeNull();
    ui.setRepo({ ...topics });
    flush();
    expect(ui.getByText("Fetch completed")).toBeTruthy();
    vi.advanceTimersByTime(3900);
    flush();
    expect(ui.queryByText("Fetch completed")).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

it("replaces repository controls with a retry and restores the clean tree", () => {
  const ui = panel({ localError: "Unable to read status" });
  expect(ui.getByText("Unable to read status")).toBeTruthy();
  expect(ui.queryByRole("textbox", { name: "Commit message" })).toBeNull();
  expect(ui.queryByRole("option")).toBeNull();
  const refresh = vi.spyOn(commands, "scmRefresh").mockResolvedValue(null);
  fireEvent.click(ui.getByRole("button", { name: "Retry" }));
  expect(refresh).toHaveBeenCalledWith(topics.repoId, "auto", "session");
  ui.setModel((draft) => {
    draft.summary.value.localError = null;
    delete draft.files.value[file.path];
  });
  flush();
  expect(ui.getByText("Working tree clean")).toBeTruthy();
  expect(ui.getByRole("textbox", { name: "Commit message" })).toBeTruthy();
});

it("invalidates working diffs after stage completes in the captured workspace", async () => {
  let finish!: (value: null) => void;
  vi.spyOn(commands, "gitStage").mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const env = { kind: "wsl", distro: "Debian" } as const;
  const ui = panel({}, file, env);
  const listener = vi.fn();
  const unsubscribe = onRepositoryChanged(listener);
  try {
    fireEvent.click(ui.getByRole("checkbox", { name: "Stage src/file.ts" }));
    expect(listener).not.toHaveBeenCalled();
    ui.setRepo({ ...topics, repoId: "2", repoRoot: "/other" });
    flush();
    finish(null);
    await settle();
    expect(listener).toHaveBeenCalledExactlyOnceWith("/repo", env);
  } finally {
    unsubscribe();
  }
});
