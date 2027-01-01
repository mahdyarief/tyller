import { commands, type GitChangedFile_Serialize, type ScmSummary_Serialize, type ScmTopics, type WorkspaceEnv } from "@/core/commands";
import { notifyRepositoryChanged, requestFileRefresh } from "@/core/gitChanges";
import { IS_MAC, IS_WINDOWS } from "@/core/platform";
import { useStateStreamToken, useTopic } from "@/core/state";
import { createMemo, createSignal, createUniqueId, onCleanup, untrack } from "solid-js";
import { fileName } from "./ChangedFileRow";
import type { HunkTarget } from "./HunkDialog";
import type { Draft, Feedback, Props, RepoAction } from "./repositoryPanelModel";
import { emptyDraft } from "./repositoryPanelModel";

export type RepositoryPanelProps = {
  panel: Props;
  topics: ScmTopics;
  draft?: Draft;
  action?: RepoAction;
  run(
    label: string,
    perform: () => Promise<string> | Promise<void>,
    onComplete?: () => void,
  ): Promise<void>;
  reportFeedback(feedback: Feedback): void;
  updateDraft(update: (current: Draft | undefined) => Draft | undefined): void;
};

export function createRepositoryPanel(props: RepositoryPanelProps) {
  const panel = () => props.panel;
  const topics = untrack(() => props.topics);
  const summaryStore = useTopic(topics.summaryTopic) as {
    value?: ScmSummary_Serialize;
  };
  const filesStore = useTopic(topics.filesTopic) as {
    value?: Record<string, GitChangedFile_Serialize>;
  };
  const token = useStateStreamToken();
  const summary = () => summaryStore.value;
  const repo = () => topics.repoRoot;
  const workspace = () => panel().workspace;
  const files = createMemo(() => Object.values(filesStore.value ?? {}));
  const draft = () =>
    props.draft?.repoId === topics.repoId ? props.draft : undefined;
  const message = () => draft()?.message ?? "";
  const amend = () => draft()?.amend ?? false;
  const selected = () => draft()?.selected;
  const editDraft = (
    edit: Partial<Pick<Draft, "message" | "amend" | "selected">>,
  ) =>
    props.updateDraft((current) => {
      const previous =
        current?.repoId === topics.repoId ? current : emptyDraft(topics.repoId);
      return {
        ...previous,
        ...edit,
        edit:
          edit.message !== undefined || edit.amend !== undefined
            ? Symbol()
            : previous.edit,
      };
    });
  const busy = () => props.action?.busy;
  const feedback = () => props.action?.feedback;
  const repoLabel = () =>
    fileName(repo(), IS_WINDOWS && workspace()?.kind !== "wsl");
  const [discard, setDiscard] =
    createSignal<readonly GitChangedFile_Serialize[]>();
  const [hunkTarget, setHunkTarget] = createSignal<HunkTarget>();
  const amendId = createUniqueId();
  let active = true;
  let work: HTMLDivElement | undefined;
  onCleanup(() => {
    active = false;
  });

  function runMutation(
    label: string,
    perform: (
      root: string,
      env: WorkspaceEnv | null,
    ) => Promise<string> | Promise<void>,
  ) {
    const root = repo();
    const env = workspace();
    return props.run(
      label,
      () => perform(root, env),
      () => notifyRepositoryChanged(root, env),
    );
  }

  function stage(paths: string[], unstage: boolean) {
    if (!paths.length) return;
    void runMutation(unstage ? "Unstaging…" : "Staging…", async (root, env) => {
      const operation = unstage ? commands.gitUnstage : commands.gitStage;
      await operation(root, paths, env);
    });
  }

  function confirmDiscard(files: readonly GitChangedFile_Serialize[]) {
    setDiscard(undefined);
    void runMutation("Discarding…", async (root, env) => {
      const entries = files.map(({ path, untracked }) => ({ path, untracked }));
      let completed = false;
      try {
        await commands.gitDiscard(root, entries, env);
        completed = true;
      } finally {
        // Restore may succeed before clean fails. One collapsed directory
        // can also contain both removed and locked files.
        if (completed || entries.length > 1 || entries[0]?.path.endsWith("/"))
          requestFileRefresh(
            root,
            env,
            entries.map(({ path }) => path),
          );
      }
    });
  }

  const canCommit = () =>
    !busy() && (amend() || (!!summary()?.stagedCount && !!message().trim()));
  const commitHint = () => {
    if (busy()) return "Wait for the current Git action to finish.";
    if (!amend() && !summary()?.stagedCount)
      return "Stage changes to enable commit.";
    if (!amend() && !message().trim())
      return "Enter a commit message to enable commit.";
    return `Commit with ${IS_MAC ? "⌘↩" : "Ctrl+Enter"}.`;
  };

  function commit() {
    if (!canCommit()) return;
    const isAmend = amend();
    const text = message().trim();
    const submitted = draft();
    void runMutation(
      isAmend ? "Amending…" : "Committing…",
      async (root, env) => {
        const result = await commands.gitCommit(
          root,
          isAmend ? { amend: text } : text,
          env,
        );
        props.updateDraft((current) =>
          current?.repoId === topics.repoId && current.edit === submitted?.edit
            ? { ...current, message: "", amend: false, edit: Symbol() }
            : current,
        );
        return `${isAmend ? "Amended" : "Committed"} ${result.commitSha.slice(0, 7)} ${result.summary}`;
      },
    );
  }

  const hasUpstream = () => !!summary()?.upstream;
  const diverged = () => !!summary()?.ahead && !!summary()?.behind;
  const pullHint = () => {
    if (busy() === "Pulling…") return "Pulling…";
    if (diverged()) return "Branch diverged — resolve in terminal";
    if (!hasUpstream()) return "No upstream configured";
    const behind = summary()?.behind ?? 0;
    if (!behind) return "Already up to date";
    return `Pull ${behind} ${behind === 1 ? "commit" : "commits"} (fast-forward)`;
  };
  const pushHint = () => {
    const status = summary();
    if (busy()) return "Wait for the current Git action to finish.";
    if (status?.isDetached) return "Switch to a branch to push.";
    if (!status?.upstream)
      return "Configure or publish this branch in the terminal to enable push.";
    if (status.behind > 0)
      return "Pull remote changes before pushing local commits.";
    if (status.ahead === 0)
      return `No local commits to push to ${status.upstream}.`;
    return `Pushes to ${status.upstream}.`;
  };
  function fetchRemote() {
    void props.run("Fetching…", async () => {
      await commands.gitFetch(repo(), workspace());
      return "Fetch completed";
    });
  }
  function pull() {
    void runMutation("Pulling…", async (root, env) => {
      await commands.gitPullFfOnly(root, env);
      return "Pull completed";
    });
  }
  function push() {
    const upstream = summary()?.upstream;
    void props.run("Pushing…", async () => {
      const result = await commands.gitPush(repo(), null, workspace());
      return result.pushed
        ? upstream
          ? `Pushed to ${upstream}`
          : "Push completed"
        : "Nothing to push";
    });
  }
  function refresh() {
    const session = token();
    if (!session) return;
    void props.run("Refreshing…", async () => {
      await commands.scmRefresh(topics.repoId, "auto", session);
    });
  }

  function reportOpenError(error: unknown) {
    if (active) props.reportFeedback({ kind: "error", text: String(error) });
  }

  function openDiff(file: GitChangedFile_Serialize, staged: boolean) {
    editDraft({ selected: file.path });
    void Promise.resolve(
      panel().onOpenDiff({
        kind: "gitDiff",
        path: file.path,
        repoRoot: repo(),
        mode: staged ? "+" : "-",
        originalPath: file.originalPath,
        pin: false,
      }),
    ).catch(reportOpenError);
  }

  const status = createMemo<Feedback | undefined>(() => {
    const local = feedback();
    if (local?.kind === "error") return local;
    const remoteError = summary()?.lastRemoteError;
    return remoteError ? { kind: "error", text: remoteError } : local;
  });
  return {
    repo,
    workspace,
    busy,
    runMutation,
    panel,
    repoLabel,
    summary,
    hasUpstream,
    fetchRemote,
    pullHint,
    diverged,
    pull,
    token,
    refresh,
    reportOpenError,
    get work() { return work; },
    set work(value: typeof work) { work = value; },
    message,
    editDraft,
    canCommit,
    commit,
    amendId,
    amend,
    commitHint,
    pushHint,
    push,
    status,
    feedback,
    files,
    selected,
    stage,
    setDiscard,
    openDiff,
    setHunkTarget,
    discard,
    confirmDiscard,
    hunkTarget,
  };
}
