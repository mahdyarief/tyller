import {
  commands,
  type GitChangedFile_Serialize,
  type OpenTab_Deserialize,
  type ScmSummary_Serialize,
  type ScmTopics,
  type WorkspaceEnv,
} from "@/core/commands";
import { notifyRepositoryChanged, requestFileRefresh } from "@/core/gitChanges";
import { IS_MAC, IS_WINDOWS } from "@/core/platform";
import { useStateStreamToken, useTopic } from "@/core/state";
import { ScmTooltip } from "@/features/source-control/ScmTooltip";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { AlertDialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import { Spinner } from "@/ui/spinner";
import { Textarea } from "@/ui/textarea";
import {
  ArrowDown01Icon,
  ArrowRight01Icon,
  ArrowUp01Icon,
  CheckmarkCircle01Icon,
  Download01Icon,
  FolderCloudIcon,
  FolderGitTwoIcon,
  GitBranchIcon,
  GitCompareIcon,
  Refresh01Icon,
} from "@hugeicons/core-free-icons";
import {
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  Loading,
  Match,
  onCleanup,
  Show,
  Switch,
  untrack,
} from "solid-js";
import { BranchPicker } from "./BranchPicker";
import { RecentCommits } from "./RecentCommits";
import { WORK } from "./section";
import { ChangedFiles, fileName } from "./ChangedFiles";
import { HunkDialog, type HunkTarget } from "./HunkDialog";

// The GitHub index provides this lazy section when that feature lands.
type PullSectionProps = { repo: string; env: WorkspaceEnv | null };
const pullSections = import.meta.glob<{
  PullSection: (props: PullSectionProps) => import("solid-js").Element;
}>("../github/index.ts");
const loadPullSection = pullSections["../github/index.ts"];
const PullSection =
  loadPullSection &&
  lazy(async () => ({
    default: (await loadPullSection()).PullSection,
  }));

type Props = {
  visible?: boolean;
  topics: ScmTopics | null | undefined;
  workspace: WorkspaceEnv | null;
  openError?: string;
  fixed?: boolean;
  onRetry?(): void;
  onPinRepository?(repoRoot: string): void;
  onFollowRepositoryContext?(): void;
  onNavigateToPath?(path: string): void;
  onOpenFile?(path: string): void;
  onOpenDiff(
    tab: Extract<OpenTab_Deserialize, { kind: "gitDiff" | "gitCommitFile" }>,
  ): void | Promise<void>;
  onOpenHistory?(): void | Promise<void>;
  onOpenReview?(): void | Promise<void>;
};

/** The header the panel keeps while no repository is open: the same pill and
 * actions as a repository, idle, and the Commit Graph row. */
export function EmptyRepositoryHeader(props: {
  onRefresh?: () => void;
  onOpenHistory?: () => void;
}) {
  return (
    <>
      <header class="hit-dense [--hit-height:36px] flex shrink-0 items-center justify-between gap-2 border-b border-border/50 px-3 pb-2.5 pt-3">
        <span class="inline-flex min-w-0 items-center gap-1.5 rounded-md bg-foreground/5 px-2 py-1 text-[11.5px] font-medium leading-none">
          <Icon
            icon={FolderGitTwoIcon}
            size={12}
            class="shrink-0 text-muted-foreground"
          />
          <span class="truncate">Source Control</span>
        </span>
        <div class="flex shrink-0 items-center gap-0.5">
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label="Fetch from remote"
            title="Fetch from remote"
            disabled
          >
            <Icon icon={FolderCloudIcon} size={14} />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label="Pull (fast-forward)"
            title="No upstream configured"
            disabled
          >
            <Icon icon={Download01Icon} size={14} />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label="Refresh source control"
            title="Refresh source control"
            disabled={!props.onRefresh}
            onClick={() => props.onRefresh?.()}
          >
            <Icon icon={Refresh01Icon} size={14} />
          </Button>
        </div>
      </header>
      <Show when={props.onOpenHistory}>
        {(open) => (
          <button
            type="button"
            class="flex h-7 shrink-0 items-center gap-2 border-b border-border/40 px-3 text-left text-muted-foreground hover:bg-foreground/[0.04] hover:text-foreground"
            onClick={() => open()()}
          >
            <Icon icon={GitBranchIcon} size={13} />
            <span class="flex-1 text-xs font-medium">Commit Graph</span>
            <Icon icon={ArrowRight01Icon} size={12} class="opacity-50" />
          </button>
        )}
      </Show>
    </>
  );
}

export function PanelCenter(props: {
  title: string;
  body?: string;
  onRetry?: () => void;
}) {
  return (
    <div class="flex flex-1 flex-col items-center justify-center gap-2 p-4 text-center text-xs text-muted-foreground">
      <span class="font-medium text-foreground">{props.title}</span>
      <Show when={props.body}>
        <p>{props.body}</p>
      </Show>
      <Show when={props.onRetry}>
        {(retry) => (
          <Button size="sm" onClick={() => retry()()}>
            Retry
          </Button>
        )}
      </Show>
    </div>
  );
}

type Draft = {
  repoId: string;
  message: string;
  amend: boolean;
  selected?: string;
  edit: symbol;
};

const emptyDraft = (repoId: string): Draft => ({
  repoId,
  message: "",
  amend: false,
  edit: Symbol(),
});

export function SourceControlPanel(props: Props) {
  const [draft, setDraft] = createSignal<Draft>();
  const [actions, setActions] = createSignal<ReadonlyMap<string, RepoAction>>(
    new Map(),
  );
  const running = new Set<string>();
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let mounted = true;
  onCleanup(() => {
    mounted = false;
    for (const timer of timers.values()) clearTimeout(timer);
  });

  function updateAction(repoId: string, action?: RepoAction) {
    if (!mounted) return;
    clearTimeout(timers.get(repoId));
    timers.delete(repoId);
    setActions((current) => {
      const next = new Map(current);
      if (action) next.set(repoId, action);
      else next.delete(repoId);
      return next;
    });
    if (action?.feedback)
      timers.set(
        repoId,
        setTimeout(() => updateAction(repoId), 3900),
      );
  }

  async function run(
    repoId: string,
    label: string,
    perform: () => Promise<string> | Promise<void>,
    onComplete?: () => void,
  ) {
    if (running.has(repoId)) return;
    running.add(repoId);
    updateAction(repoId, { busy: label });
    let feedback: Feedback | undefined;
    try {
      const result = await perform();
      if (result) feedback = { kind: "success", text: result };
    } catch (error) {
      feedback = { kind: "error", text: String(error) };
    } finally {
      running.delete(repoId);
      updateAction(repoId, feedback && { feedback });
      onComplete?.();
    }
  }
  return (
    <Show when={props.visible !== false}>
      <aside
        class="flex h-full min-w-0 flex-col [contain:layout_style]"
        aria-label="Source control"
      >
        <Show
          when={props.topics}
          keyed
          fallback={
            <>
              <EmptyRepositoryHeader
                onRefresh={props.onRetry}
                onOpenHistory={
                  props.onOpenHistory
                    ? () =>
                        void Promise.resolve(props.onOpenHistory?.()).catch(
                          console.error,
                        )
                    : undefined
                }
              />
              <PanelCenter
                title={
                  props.openError
                    ? "Source control error"
                    : props.topics === undefined
                      ? "Loading repository"
                      : "No repository"
                }
                body={
                  props.openError ??
                  (props.topics === null
                    ? "The active workspace is not inside a Git repository."
                    : undefined)
                }
                onRetry={props.openError ? props.onRetry : undefined}
              />
            </>
          }
        >
          {(topics) => (
            <RepositoryPanel
              panel={props}
              topics={topics}
              draft={draft()}
              action={actions().get(topics.repoId)}
              run={(label, perform, onComplete) =>
                run(topics.repoId, label, perform, onComplete)
              }
              reportFeedback={(feedback) => {
                if (!running.has(topics.repoId))
                  updateAction(topics.repoId, { feedback });
              }}
              updateDraft={(update) => setDraft(update)}
            />
          )}
        </Show>
      </aside>
    </Show>
  );
}

type Feedback = { kind: "success" | "error"; text: string };
type RepoAction = { busy?: string; feedback?: Feedback };

function RepositoryPanel(props: {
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
}) {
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

  return (
    <>
      <header class="hit-dense [--hit-height:36px] flex shrink-0 items-center justify-between gap-2 border-b border-border/50 px-3 pb-2.5 pt-3">
        <div class="flex min-w-0 items-center gap-1.5">
          <BranchPicker
            repo={repo()}
            env={workspace()}
            busy={!!busy()}
            mutate={runMutation}
            onOpen={panel().onNavigateToPath}
            onPin={!panel().fixed ? panel().onPinRepository : undefined}
            onFollow={
              panel().fixed ? panel().onFollowRepositoryContext : undefined
            }
            label="Switch branch"
            triggerClass="inline-flex min-w-0 cursor-pointer items-center gap-1.5 rounded-md bg-foreground/5 px-2 py-1 text-[11.5px] font-medium leading-none hover:bg-foreground/10"
          >
            <Icon
              icon={FolderGitTwoIcon}
              size={12}
              class="shrink-0 text-muted-foreground"
            />
            <span class="max-w-22 truncate">{repoLabel()}</span>
            <span class="text-muted-foreground/60">/</span>
            <span class="max-w-24 truncate">
              {summary()?.branch || "Loading"}
            </span>
          </BranchPicker>
          <Show when={summary()?.ahead}>
            {(count) => (
              <span
                title="Commits ahead"
                class="flex items-center rounded-md border border-border/60 px-1 py-0.5 text-[10px] text-muted-foreground"
              >
                <Icon icon={ArrowUp01Icon} size={9} />
                {count()}
              </span>
            )}
          </Show>
          <Show when={summary()?.behind}>
            {(count) => (
              <span
                title="Commits behind"
                class="flex items-center rounded-md border border-border/60 px-1 py-0.5 text-[10px] text-muted-foreground"
              >
                <Icon icon={ArrowDown01Icon} size={9} />
                {count()}
              </span>
            )}
          </Show>
          <Show when={summary()?.isDetached}>
            <span class="rounded bg-muted/55 px-1.5 py-0.5 text-[10px] font-medium uppercase tracking-wider text-muted-foreground">
              detached
            </span>
          </Show>
        </div>
        <div class="flex shrink-0 items-center gap-0.5">
          <ScmTooltip
            label="Fetch from remote"
            side="bottom"
            size="icon-xs"
            variant="ghost"
            aria-label="Fetch from remote"
            disabled={!!busy() || !hasUpstream()}
            onClick={fetchRemote}
          >
            <Show
              when={busy() === "Fetching…"}
              fallback={<Icon icon={FolderCloudIcon} size={14} />}
            >
              <Spinner class="size-3" />
            </Show>
          </ScmTooltip>
          <ScmTooltip
            label={pullHint()}
            side="bottom"
            size="icon-xs"
            variant="ghost"
            aria-label="Pull (fast-forward)"
            disabled={
              !!busy() || !hasUpstream() || !summary()?.behind || diverged()
            }
            onClick={pull}
          >
            <Show
              when={busy() === "Pulling…"}
              fallback={<Icon icon={Download01Icon} size={14} />}
            >
              <Spinner class="size-3" />
            </Show>
          </ScmTooltip>
          <ScmTooltip
            label="Refresh source control"
            side="bottom"
            size="icon-xs"
            variant="ghost"
            aria-label="Refresh source control"
            disabled={!!busy() || !token()}
            onClick={refresh}
          >
            <Show
              when={busy() === "Refreshing…"}
              fallback={<Icon icon={Refresh01Icon} size={14} />}
            >
              <Spinner class="size-3" />
            </Show>
          </ScmTooltip>
        </div>
      </header>
      <Show when={panel().onOpenHistory}>
        {(open) => (
          <button
            type="button"
            class="flex h-7 shrink-0 items-center gap-2 border-b border-border/40 px-3 text-left text-muted-foreground hover:bg-foreground/[0.04] hover:text-foreground"
            onClick={() =>
              void Promise.resolve(open()()).catch(reportOpenError)
            }
          >
            <Icon icon={GitBranchIcon} size={13} />
            <span class="flex-1 text-xs font-medium">Commit Graph</span>
            <Icon icon={ArrowRight01Icon} size={12} class="opacity-50" />
          </button>
        )}
      </Show>
      <Show when={panel().onOpenReview}>
        {(open) => (
          <button
            type="button"
            class="flex h-7 shrink-0 items-center gap-2 border-b border-border/40 px-3 text-left text-muted-foreground hover:bg-foreground/[0.04] hover:text-foreground"
            onClick={() =>
              void Promise.resolve(open()()).catch(reportOpenError)
            }
          >
            <Icon icon={GitCompareIcon} size={13} />
            <span class="flex-1 text-xs font-medium">Review Changes</span>
            <Icon icon={ArrowRight01Icon} size={12} class="opacity-50" />
          </button>
        )}
      </Show>

      <Switch fallback={<PanelCenter title="Loading repository" />}>
        <Match when={summary()?.localError}>
          {(error) => (
            <PanelCenter
              title="Source control error"
              body={error()}
              onRetry={refresh}
            />
          )}
        </Match>
        <Match when={summary() && !summary()?.isLoading}>
          <div
            ref={(element) => {
              work = element;
            }}
            class="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto"
          >
            <div class="relative shrink-0 space-y-2 border-b border-border/40 bg-gradient-to-b from-card/65 to-card/30 p-2.5">
              <div class="relative rounded-lg border border-border/70 bg-background/95 shadow-sm">
                <Textarea
                  aria-label="Commit message"
                  placeholder="Commit message"
                  value={message()}
                  disabled={!!busy()}
                  class="min-h-[72px] resize-none rounded-lg border-0 bg-transparent px-3 pb-7 pt-2.5 text-xs shadow-none focus-visible:ring-0"
                  onInput={(event) =>
                    editDraft({ message: event.currentTarget.value })
                  }
                  onKeyDown={(event) => {
                    if (!(event.metaKey || event.ctrlKey) || event.isComposing)
                      return;
                    if (event.key === "Enter" && canCommit()) {
                      event.preventDefault();
                      commit();
                    }
                  }}
                />
                <span class="pointer-events-none absolute bottom-2.5 left-3 text-[10px] text-muted-foreground">
                  {message().length
                    ? `Ch: ${message().length}`
                    : `${IS_MAC ? "⌘↩" : "Ctrl+Enter"} to commit`}
                </span>
              </div>
              <label
                for={amendId}
                class="flex w-fit cursor-pointer items-center gap-2 pl-1 text-[11px] text-muted-foreground"
              >
                <Checkbox
                  id={amendId}
                  checked={amend()}
                  disabled={!!busy()}
                  onCheckedChange={(amend) => editDraft({ amend })}
                />
                Amend last commit
              </label>
              <div class="flex min-w-0 items-center gap-1.5 text-[10.5px] text-muted-foreground">
                <span
                  aria-hidden="true"
                  class={[
                    "size-1.5 shrink-0 rounded-full",
                    canCommit()
                      ? "bg-foreground/80"
                      : summary()?.stagedCount
                        ? "bg-muted-foreground/60"
                        : "bg-muted-foreground/30",
                  ]}
                />
                <span class="truncate font-medium text-foreground/85">
                  {summary()?.stagedCount
                    ? `${summary()?.stagedCount} ${summary()?.stagedCount === 1 ? "file" : "files"} staged`
                    : "Nothing staged"}
                </span>
                <span class="ml-auto shrink-0 truncate text-muted-foreground/65">
                  {summary()?.upstream ?? "No upstream"}
                </span>
              </div>
              <div class="grid grid-cols-2 gap-1.5">
                <ScmTooltip
                  label={commitHint()}
                  side="bottom"
                  wide
                  type="button"
                  size="sm"
                  class="font-semibold shadow-sm"
                  disabled={!canCommit()}
                  onClick={commit}
                >
                  {busy() === "Committing…" || busy() === "Amending…"
                    ? busy()
                    : amend()
                      ? "Amend"
                      : "Commit"}
                </ScmTooltip>
                <ScmTooltip
                  label={pushHint()}
                  side="bottom"
                  wide
                  wrap
                  type="button"
                  size="sm"
                  variant="secondary"
                  disabled={
                    !!busy() ||
                    !hasUpstream() ||
                    !!summary()?.behind ||
                    summary()?.isDetached
                  }
                  onClick={push}
                >
                  {busy() === "Pushing…" ? busy() : "Push"}
                </ScmTooltip>
              </div>
              <Show when={busy()}>
                {(activity) => (
                  <div
                    role="status"
                    class="flex items-center gap-1.5 text-[11px] text-muted-foreground"
                  >
                    <Spinner class="size-3" />
                    {activity()}
                  </div>
                )}
              </Show>
              <Show when={status()}>
                {(item) => (
                  <div
                    role={item().kind === "error" ? "alert" : "status"}
                    class={[
                      "break-words text-[11px]",
                      item().kind === "error"
                        ? "text-destructive"
                        : "text-muted-foreground",
                      item() === feedback() &&
                        "motion-safe:animate-out motion-safe:fade-out-0 motion-safe:fill-mode-forwards motion-safe:delay-[3600ms] motion-safe:duration-300",
                    ]}
                  >
                    {item().text}
                  </div>
                )}
              </Show>
            </div>
            <Show when={summary()?.truncated}>
              <p class="px-3 py-1 text-[11px] text-muted-foreground">
                Showing a limited set of changed files.
              </p>
            </Show>
            <Show when={diverged()}>
              <p class="mx-2 mt-1 rounded-md border border-border/60 bg-foreground/[0.04] px-2 py-1.5 text-[10.5px] text-muted-foreground">
                Diverged from upstream — resolve in terminal
              </p>
            </Show>
            <Show
              when={files().length}
              fallback={
                <div class="flex min-h-0 flex-1 flex-col items-center justify-center gap-1.5 px-4 text-center">
                  <div class="flex size-8 items-center justify-center rounded-lg border border-border/55 text-muted-foreground">
                    <Icon
                      icon={CheckmarkCircle01Icon}
                      size={16}
                      strokeWidth={1.6}
                    />
                  </div>
                  <div class="text-[12px] font-medium text-foreground">
                    Working tree clean
                  </div>
                  <div class="text-[10.5px] leading-snug text-muted-foreground">
                    on{" "}
                    <span class="font-mono text-foreground/80">
                      {repoLabel()}
                    </span>
                  </div>
                </div>
              }
            >
              <ChangedFiles
                repoRoot={repo()}
                workspace={workspace()}
                files={files()}
                selected={selected()}
                busy={!!busy()}
                truncated={!!summary()?.truncated}
                onStage={stage}
                onRefresh={refresh}
                onDiscard={(files) => setDiscard(files)}
                onOpen={openDiff}
                onHunks={setHunkTarget}
                onOpenFile={panel().onOpenFile}
                onError={reportOpenError}
              />
            </Show>
          </div>
          {PullSection &&
            workspace()?.kind !== "ssh" &&
            workspace()?.kind !== "wsl" && (
              <Loading>
                <PullSection repo={repo()} env={workspace()} />
              </Loading>
            )}
          <RecentCommits
            repo={repo()}
            env={workspace()}
            version={[
              summary()?.branch,
              summary()?.ahead,
              summary()?.behind,
              summary()?.upstream,
              summary()?.changedCount,
              summary()?.stagedCount,
            ].join()}
            ahead={summary()?.ahead ?? 0}
            upstream={summary()?.upstream}
            spare={() => (work ? Math.max(0, work.offsetHeight - WORK) : 0)}
            onOpen={(tab) =>
              void Promise.resolve(panel().onOpenDiff(tab)).catch(
                reportOpenError,
              )
            }
          />
        </Match>
      </Switch>

      <Show when={discard()} keyed>
        {(files) => (
          <AlertDialog
            title="Discard changes?"
            description={
              files.length === 1
                ? `Discard changes in “${files[0].path}”? This cannot be undone.`
                : `Discard unstaged changes in ${files.length} files? This cannot be undone.`
            }
            onDismiss={() => setDiscard(undefined)}
          >
            <div class="flex justify-end gap-2">
              <Button
                size="sm"
                variant="outline"
                data-dialog-initial-focus
                onClick={() => setDiscard(undefined)}
              >
                Cancel
              </Button>
              <Button
                size="sm"
                variant="destructive"
                onClick={() => confirmDiscard(files)}
              >
                Discard
              </Button>
            </div>
          </AlertDialog>
        )}
      </Show>
      <Show when={hunkTarget()} keyed>
        {(target) => (
          <HunkDialog
            repoRoot={repo()}
            workspace={workspace()}
            target={target}
            onDismiss={() => setHunkTarget(undefined)}
          />
        )}
      </Show>
    </>
  );
}
