import { type OpenTab_Deserialize, type ScmTopics, type WorkspaceEnv } from "@/core/commands";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { ArrowRight01Icon, Download01Icon, FolderCloudIcon, FolderGitTwoIcon, GitBranchIcon, Refresh01Icon } from "@hugeicons/core-free-icons";
import { createSignal, onCleanup, Show } from "solid-js";
import { RepositoryPanel } from "./RepositoryPanel";

export type Props = {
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

export type Draft = {
  repoId: string;
  message: string;
  amend: boolean;
  selected?: string;
  edit: symbol;
};

export const emptyDraft = (repoId: string): Draft => ({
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

export type Feedback = { kind: "success" | "error"; text: string };

export type RepoAction = { busy?: string; feedback?: Feedback };
