import type { WorkspaceEnv } from "@/core/commands";
import { IS_MAC } from "@/core/platform";
import { ScmTooltip } from "@/features/source-control/ScmTooltip";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { AlertDialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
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
import { Loading, lazy, Match, Show, Switch } from "solid-js";
import { BranchPicker } from "./BranchPicker";
import { ChangedFiles } from "./ChangedFiles";
import { HunkDialog } from "./HunkDialog";
import { RecentCommits } from "./RecentCommits";
import type { RepositoryPanelProps } from "./repositoryPanelState";
import { createRepositoryPanel } from "./repositoryPanelState";
import { PanelCenter } from "./SourceControlPanel";
import { WORK } from "./section";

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

export function RepositoryPanel(props: RepositoryPanelProps) {
  const repoState: ReturnType<typeof createRepositoryPanel> = createRepositoryPanel(props);
  const { repo, workspace, busy, runMutation, panel, repoLabel, summary, hasUpstream, fetchRemote, pullHint, diverged, pull, token, refresh, reportOpenError, message, editDraft, canCommit, commit, amendId, amend, commitHint, pushHint, push, status, feedback, files, selected, stage, setDiscard, openDiff, setHunkTarget, discard, confirmDiscard, hunkTarget } = repoState;

  return (
    <>
      <header class="hit-dense [--hit-height:36px] flex shrink-0 flex-wrap items-center justify-between gap-x-2 gap-y-1 border-b border-border/50 px-3 pb-2.5 pt-3">
        {/* In a narrow sidebar the names keep the line and the actions wrap. */}
        <div class="flex min-w-0 flex-[1_1_9rem] items-center gap-1.5">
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
            <span class="text-muted-foreground">/</span>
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
        <div class="ml-auto flex shrink-0 items-center gap-0.5">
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
              repoState.work = element;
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
                <span class="ml-auto shrink-0 truncate text-muted-foreground">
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
            spare={() => (repoState.work ? Math.max(0, repoState.work.offsetHeight - WORK) : 0)}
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
