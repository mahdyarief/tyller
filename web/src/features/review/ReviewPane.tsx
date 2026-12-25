import {
  commands,
  type PageFile_Serialize,
  type PageScope,
  type ReviewPage_Serialize,
  type TurnView_Serialize,
  type UndoOutcome_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import {
  notifyRepositoryChanged,
  onRepositoryChanged,
  requestFileRefresh,
} from "@/core/gitChanges";
import { IS_WINDOWS } from "@/core/platform";
import { displayAgent } from "@/features/agents/lib/format";
import { accent, fileName } from "@/features/source-control/ChangedFiles";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { AlertDialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import { type MenuAction, MenuActions } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { Select } from "@/ui/select";
import { Spinner } from "@/ui/spinner";
import { Textarea } from "@/ui/textarea";
import { VirtualList } from "@/ui/virtual-list/VirtualList";
import {
  Cancel01Icon,
  MoreHorizontalIcon,
  Refresh01Icon,
} from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  type Element,
  For,
  Loading,
  lazy,
  Match,
  onCleanup,
  Show,
  Switch,
  untrack,
} from "solid-js";
import { Counts, FileDiff } from "./FileDiff";
import {
  clock,
  commentTarget,
  commentText,
  files as countFiles,
  type Draft,
  gaveUpText,
  problemText,
  type ReviewAgent,
  refusalText,
  STATUS_LETTER,
  turnLabel,
} from "./model";
import { reviewPull, selectReviewPull } from "./pullSelection";
import { RestoreDialog } from "./RestoreDialog";

const ItemView = lazy(() => import("@/features/github/ItemView"), {
  export: "ItemView",
});

const VIEWS = [
  ["turn", "Turn", "What one agent turn changed"],
  ["new", "New", "Everything since you last marked it reviewed"],
  ["uncommitted", "Uncommitted", "Everything not committed yet"],
  ["branch", "Branch", "Everything this branch changed"],
] as const;

/** The least time between two looks at the folder while agents write in it. */
const REFRESH_MS = 1_000;

type Notice = { text: string; error?: boolean; undo?: number };
type Kept = {
  scope: PageScope;
  notice?: Notice;
  chosen?: string;
  fileOpen: boolean;
  draft?: Draft;
  comment: string;
  /**
   * What was undone here, by the number that undoes it again. A finished turn
   * keeps showing its changes.
   */
  undone: ReadonlyMap<string, number | null>;
};
/** By repository: crossing phone width builds the pane again. */
export const kept = new Map<string, Kept>();

type ReviewPaneProps = {
  repoRoot: string;
  workspace: WorkspaceEnv | null;
  visible: boolean;
  /** Changes when the repository may have. */
  revision?: unknown;
  agents: readonly ReviewAgent[];
  /** Puts text into an agent's input without Enter. Asks `may` right before. */
  insert(
    agent: ReviewAgent,
    text: string,
    may: () => boolean,
  ): Promise<boolean>;
};

export function ReviewPane(props: ReviewPaneProps) {
  const target = () => {
    const pull = reviewPull();
    return pull?.folder === props.repoRoot &&
      (!props.workspace || props.workspace.kind === "local")
      ? pull
      : undefined;
  };
  return (
    <Show when={target()} keyed fallback={<LocalReviewPane {...props} />}>
      {(pull) => (
        <Show when={props.visible}>
          <Loading>
            <ItemView item={pull} onClose={() => selectReviewPull(undefined)} />
          </Loading>
        </Show>
      )}
    </Show>
  );
}

function LocalReviewPane(props: ReviewPaneProps) {
  const before = untrack(() => kept.get(props.repoRoot));
  const [scope, setScope] = createSignal<PageScope>(
    before?.scope ?? { kind: "latest" },
  );
  const [shown, setShown] = createSignal<ReviewPage_Serialize>();
  const [problem, setProblem] = createSignal<string>();
  const [loading, setLoading] = createSignal(true);
  const [behind, setBehind] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<Notice | undefined>(before?.notice);
  const [chosen, setChosen] = createSignal(before?.chosen);
  // Only a narrow card shows one of the two at a time.
  const [fileOpen, setFileOpen] = createSignal(before?.fileOpen ?? false);
  const [draft, setDraft] = createSignal<Draft | undefined>(before?.draft);
  const [comment, setComment] = createSignal(before?.comment ?? "");
  const [goBack, setGoBack] = createSignal<TurnView_Serialize>();
  const [stopping, setStopping] = createSignal(false);
  const [undone, setUndone] = createSignal<Kept["undone"]>(
    before?.undone ?? new Map(),
  );
  createEffect(
    (): Kept => ({
      scope: scope(),
      notice: notice(),
      chosen: chosen(),
      fileOpen: fileOpen(),
      draft: draft(),
      comment: comment(),
      undone: undone(),
    }),
    (now) =>
      void kept.set(
        untrack(() => props.repoRoot),
        now,
      ),
  );
  const listId = createUniqueId();
  let pane!: HTMLDivElement;
  let list: HTMLDivElement | undefined;
  let commentBox: HTMLTextAreaElement | undefined;

  const page = () => shown()?.page;
  const turns = () => shown()?.turns;
  const turn = createMemo(() => {
    const current = page()?.scope;
    return current?.kind === "turn"
      ? turns()?.turns.find((item) => item.id === current.id)
      : undefined;
  });
  const file = createMemo(() => {
    const all = page()?.files ?? [];
    return all.find((item) => item.path === chosen()) ?? all[0];
  });

  let alive = true;
  let request = 0;
  let started = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    alive = false;
    clearTimeout(timer);
  });

  async function load() {
    clearTimeout(timer);
    timer = undefined;
    const id = ++request;
    setLoading(true);
    setBehind(false);
    try {
      const result = await commands.reviewPage(
        untrack(() => props.repoRoot),
        untrack(scope),
        untrack(() => props.workspace),
      );
      if (!alive || id !== request) return;
      setShown(result);
      setProblem(undefined);
      const { following, off } = result.turns;
      if (!following && !off && !started) {
        started = true;
        await follow(true);
      }
    } catch (cause) {
      if (alive && id === request) setProblem(problemText(cause));
    } finally {
      if (alive && id === request) setLoading(false);
    }
  }

  // Nothing moves under a person who is writing a comment.
  const mayMove = () =>
    !untrack(shown) || !untrack(draft) || !untrack(comment).trim();
  function refreshSoon() {
    timer ??= setTimeout(() => {
      timer = undefined;
      if (untrack(loading) || untrack(busy)) refreshSoon();
      else if (mayMove()) void load();
      else setBehind(true);
    }, REFRESH_MS);
  }
  onCleanup(
    onRepositoryChanged((root) => {
      if (root === untrack(() => props.repoRoot)) refreshSoon();
    }),
  );
  let seen = false;
  createEffect(
    () =>
      [
        props.visible,
        props.revision,
        // A turn begins or ends when an agent's state changes.
        props.agents.map((agent) => `${agent.pane}:${agent.status}`).join(),
      ] as const,
    ([visible]) => {
      if (!visible) {
        seen = false;
        return;
      }
      if (seen) refreshSoon();
      else if (mayMove()) void load();
      else setBehind(true);
      seen = true;
    },
  );
  function show(next: PageScope) {
    setScope(next);
    setChosen(undefined);
    setFileOpen(false);
    // The signal is read by `load` after this turn of the event loop.
    queueMicrotask(() => void load());
  }

  async function follow(on: boolean) {
    setStopping(false);
    setBusy(true);
    try {
      await commands.reviewFollow(props.repoRoot, on, props.workspace);
      if (!alive) return;
      setNotice({
        text: on
          ? "From now on Tyller keeps what each agent turn changes in this repository. You can turn it off in the menu above."
          : "Agent turns are no longer kept here. The kept ones were deleted.",
      });
      if (!on) setUndone(new Map());
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  /** Every way files change here: one at a time, and each can be undone. */
  async function change(
    text: (paths: string[]) => string,
    run: () => Promise<UndoOutcome_Serialize>,
    after?: (outcome: UndoOutcome_Serialize) => void,
  ) {
    if (busy()) return;
    const { repoRoot, workspace } = props;
    setBusy(true);
    setNotice(undefined);
    try {
      const outcome = await run();
      if (outcome.done) {
        requestFileRefresh(repoRoot, workspace, outcome.paths);
        notifyRepositoryChanged(repoRoot, workspace);
      }
      if (!alive) return;
      if (outcome.done) {
        const notes = [text(outcome.paths)];
        if (outcome.skipped.length)
          notes.push(
            `Left alone: ${outcome.skipped.map((item) => item.path).join(", ")}.`,
          );
        if (outcome.stagedKept)
          notes.push("The staged version was left as it is.");
        if (outcome.paths.length && outcome.undo === null)
          notes.push("This cannot be undone.");
        setNotice({ text: notes.join(" "), undo: outcome.undo ?? undefined });
        after?.(outcome);
      } else if (outcome.refusal)
        setNotice({ text: refusalText(outcome.refusal), error: true });
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  const pieceKey = (path: string, hunk?: string) =>
    `${page()?.from}:${page()?.to}:${path}:${hunk ?? ""}`;
  function undoPiece(target: PageFile_Serialize, hunk?: string) {
    const current = page();
    if (!current) return;
    const key = pieceKey(target.path, hunk);
    void change(
      () => `Undone in ${target.path}.`,
      () =>
        commands.reviewUndo(
          props.repoRoot,
          {
            from: current.from,
            to: current.to,
            path: target.path,
            oldPath: target.oldPath,
            hunk,
          },
          props.workspace,
        ),
      (outcome) => setUndone((all) => new Map(all).set(key, outcome.undo)),
    );
  }
  function takeBack(id: number) {
    void change(
      (paths) => `Brought back ${countFiles(paths.length)}.`,
      () =>
        commands.reviewRestore(
          props.repoRoot,
          { kind: "undo", id },
          null,
          props.workspace,
        ),
      () =>
        setUndone((all) => new Map([...all].filter(([, undo]) => undo !== id))),
    );
  }
  function restore(id: number, tree: string) {
    setGoBack(undefined);
    void change(
      (paths) =>
        `Went back to before the turn: ${countFiles(paths.length)} changed.`,
      () =>
        commands.reviewRestore(
          props.repoRoot,
          { kind: "beforeTurn", id },
          tree,
          props.workspace,
        ),
    );
  }
  async function markReviewed() {
    const current = page();
    if (!current || busy()) return;
    setBusy(true);
    try {
      await commands.reviewMarkReviewed(
        props.repoRoot,
        current.to,
        current.leftOut,
        props.workspace,
      );
      if (alive) setNotice(undefined);
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  const target = createMemo(() => commentTarget(turn(), props.agents));
  const receiver = () => {
    const value = target();
    return "agent" in value ? value.agent : undefined;
  };
  const text = () => {
    const at = draft();
    return at ? commentText(at, comment()) : "";
  };
  async function sendComment() {
    const agent = receiver();
    if (!agent || !comment().trim() || busy()) return;
    const sent = text();
    setBusy(true);
    try {
      const done = await props.insert(agent, sent, () => {
        // It may have begun to ask while its tab came to the front.
        const now = untrack(target);
        return "agent" in now && now.agent.pane === agent.pane;
      });
      if (done && alive) {
        setDraft(undefined);
        setComment("");
        if (behind()) refreshSoon();
      }
    } finally {
      if (alive) setBusy(false);
    }
  }
  function cancelComment() {
    setDraft(undefined);
    setComment("");
    if (behind()) refreshSoon();
  }

  const menu = createMemo<MenuAction[]>(() => {
    const now = turns();
    const last = now?.lastUndo;
    const items: MenuAction[] = [];
    if (last)
      items.push(
        {
          label: `Take back the last undo (${countFiles(last.files)}, ${clock(last.at)})`,
          disabled: busy(),
          select: () => takeBack(last.id),
        },
        { label: "Turns", kind: "separator" },
      );
    items.push(
      now?.following
        ? {
            label: "Stop keeping agent turns…",
            disabled: busy(),
            select: () => setStopping(true),
          }
        : {
            label: "Keep agent turns",
            disabled: busy() || !now,
            select: () => void follow(true),
          },
    );
    return items;
  });

  const about = () => {
    const current = page();
    switch (current?.scope.kind) {
      case "new":
        return current.reviewedAt
          ? `Since ${clock(current.reviewedAt)}${current.reviewedOn ? ` on ${current.reviewedOn}` : ""}`
          : current.since
            ? `Since the first kept turn, ${clock(current.since)}`
            : "Since the last commit";
      case "uncommitted":
        return current.branch ? `On ${current.branch}` : "Not on a branch";
      case "branch":
        return `${current.branch ?? "This commit"} compared with ${current.base ?? "nothing"}`;
    }
  };
  const empty = () => {
    const current = page();
    switch (current?.scope.kind) {
      case "turn":
        return turn()?.running
          ? "Nothing changed in this turn yet."
          : "The files of this turn are as they were before it.";
      case "new":
        return "Nothing new to review.";
      case "uncommitted":
        return "Everything is committed.";
      default:
        return "This branch changed nothing.";
    }
  };
  const openFile = (path: string) => {
    setChosen(path);
    setFileOpen(true);
    queueMicrotask(() => {
      const back = pane.querySelector<HTMLElement>("[data-review-back]");
      if (back?.getClientRects().length) back.focus({ preventScroll: true });
    });
  };
  const rowId = (index: number) => `${listId}-${index}`;
  const fileIndex = () =>
    page()?.files.findIndex((item) => item.path === file()?.path) ?? -1;

  return (
    <div
      ref={pane}
      data-review
      class="@container flex h-full min-h-0 flex-col bg-background text-xs"
    >
      <div class="flex h-9 shrink-0 items-center gap-1 border-b border-border/60 px-2">
        <fieldset
          aria-label="View"
          class="hit-dense flex h-7 min-w-0 items-center rounded-md bg-muted/60 p-0.5"
        >
          <For each={VIEWS}>
            {([kind, label, title]) => (
              <button
                type="button"
                aria-pressed={page()?.scope.kind === kind ? "true" : "false"}
                title={
                  kind === "turn" && !turns()?.turns.length
                    ? "No agent turn was kept yet"
                    : title
                }
                disabled={kind === "turn" && !turns()?.turns.length}
                class="hit-area relative flex h-6 items-center rounded-[5px] px-2 text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/60 disabled:pointer-events-none disabled:opacity-50 aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm dark:aria-pressed:bg-input"
                onClick={() =>
                  show({ kind: kind === "turn" ? "latest" : kind })
                }
              >
                {label}
              </button>
            )}
          </For>
        </fieldset>
        <span class="flex-1" />
        <Button
          size="icon-xs"
          variant="ghost"
          aria-label="Look again"
          title="Look again"
          disabled={loading()}
          onClick={() => void load()}
        >
          <Show
            when={loading()}
            fallback={<Icon icon={Refresh01Icon} size={14} />}
          >
            <Spinner class="size-3" />
          </Show>
        </Button>
        <DropdownMenu
          label="Review options"
          align="end"
          trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
            <Button
              id={triggerId}
              size="icon-xs"
              variant="ghost"
              aria-label="Review options"
              aria-haspopup="menu"
              aria-expanded={open() ? "true" : "false"}
              aria-controls={open() ? id : undefined}
              onClick={toggle}
              onKeyDown={onKeyDown}
            >
              <Icon icon={MoreHorizontalIcon} size={14} />
            </Button>
          )}
        >
          {() => <MenuActions actions={menu} />}
        </DropdownMenu>
      </div>

      <Show when={page()}>
        <div class="flex min-h-9 shrink-0 items-center gap-2 border-b border-border/40 px-2 py-1">
          <Show
            when={turn()}
            fallback={
              <span class="min-w-0 flex-1 truncate px-1 text-muted-foreground">
                {about()}
              </span>
            }
          >
            {(current) => (
              <>
                <Select
                  label="Turn"
                  class="min-w-0 shrink"
                  value={current().id}
                  options={(turns()?.turns ?? [])
                    .map((item) => ({ value: item.id, label: turnLabel(item) }))
                    .reverse()}
                  onChange={(id) => show({ kind: "turn", id })}
                />
                <span class="flex-1" />
                <Button
                  size="sm"
                  variant="outline"
                  title="Go back to before this turn"
                  disabled={busy()}
                  onClick={() => setGoBack(current())}
                >
                  Go back…
                </Button>
              </>
            )}
          </Show>
          <Show when={page()?.scope.kind === "new" && page()?.files.length}>
            <Button
              size="sm"
              variant="outline"
              disabled={busy()}
              onClick={() => void markReviewed()}
            >
              Mark reviewed
            </Button>
          </Show>
        </div>
      </Show>

      <Show when={notice()}>
        {(current) => (
          <Strip alert={current().error}>
            <span class="min-w-0 flex-1 break-words">{current().text}</span>
            <Show when={current().undo}>
              {(id) => (
                <Button
                  size="xs"
                  variant="outline"
                  disabled={busy()}
                  onClick={() => takeBack(id())}
                >
                  Undo
                </Button>
              )}
            </Show>
            <Button
              size="icon-xs"
              variant="ghost"
              aria-label="Close message"
              onClick={() => setNotice(undefined)}
            >
              <Icon icon={Cancel01Icon} size={12} />
            </Button>
          </Strip>
        )}
      </Show>
      <Show when={turns()?.off}>
        <Strip>
          <span class="min-w-0 flex-1">Agent turns are not kept here.</span>
          <Button
            size="xs"
            variant="outline"
            disabled={busy()}
            onClick={() => void follow(true)}
          >
            Keep them
          </Button>
        </Strip>
      </Show>
      <Show when={turns()?.following && turns()?.gaveUp}>
        {(reason) => (
          <Strip>The last turn was not kept: {gaveUpText(reason())}.</Strip>
        )}
      </Show>
      <Show when={turn()?.openEnded}>
        <Strip>
          The end of this turn was not saved, so later changes show here too.
        </Strip>
      </Show>
      <Show when={turn()?.others.length}>
        <Strip>
          {turn()!.others.map(displayAgent).join(", ")} worked in this folder at
          the same time, so its changes show here too.
        </Strip>
      </Show>
      <Show when={behind()}>
        <Strip>
          <span class="min-w-0 flex-1">There may be newer changes.</span>
          <Button size="xs" variant="outline" onClick={() => void load()}>
            Show
          </Button>
        </Strip>
      </Show>

      <Switch
        fallback={
          <p
            role="status"
            class="m-auto p-4 text-center text-xs text-muted-foreground"
          >
            Looking at the files…
          </p>
        }
      >
        <Match when={problem()}>
          {(message) => (
            <div class="m-auto flex max-w-sm flex-col items-center gap-2 p-4 text-center">
              <p role="alert" class="break-words">
                {message()}
              </p>
              <Button
                size="sm"
                variant="outline"
                onClick={() => show({ kind: "latest" })}
              >
                Try again
              </Button>
            </div>
          )}
        </Match>
        <Match when={page() && !page()!.files.length}>
          <div class="m-auto flex max-w-sm flex-col items-center gap-2 p-4 text-center text-muted-foreground">
            <p>{empty()}</p>
            <Show when={page()?.scope.kind !== "branch" && page()?.base}>
              {(base) => (
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => show({ kind: "branch" })}
                >
                  Compare with {base()}
                </Button>
              )}
            </Show>
            <LeftOut paths={page()!.leftOut.map((item) => item.path)} />
          </div>
        </Match>
        <Match when={file()}>
          {(current) => (
            <div class="flex min-h-0 flex-1 flex-col @3xl:flex-row">
              <div
                class={[
                  "min-h-0 flex-1 flex-col @lg:flex @lg:h-(--list) @lg:flex-none @lg:border-b @lg:border-border/60 @3xl:h-auto @3xl:w-60 @3xl:border-r @3xl:border-b-0",
                  fileOpen() ? "hidden" : "flex",
                ]}
                // Above the diff it takes no more room than it needs.
                style={{
                  "--list": `min(30%, ${page()!.files.length * 30 + (page()!.leftOut.length || page()!.truncated ? 40 : 10)}px)`,
                }}
              >
                <VirtualList
                  class="min-h-0 flex-1 overflow-x-hidden px-1.5 py-1 outline-none focus-visible:ring-1 focus-visible:ring-primary/30"
                  role="listbox"
                  aria-label="Changed files"
                  aria-activedescendant={rowId(fileIndex())}
                  tabindex={0}
                  elementRef={(element) => {
                    list = element;
                  }}
                  keepMountedKey={current().path}
                  items={page()!.files}
                  getKey={(item) => item.path}
                  rowHeight={30}
                  onKeyDown={(event) => {
                    const all = page()!.files;
                    const step =
                      event.key === "ArrowDown"
                        ? 1
                        : event.key === "ArrowUp"
                          ? -1
                          : 0;
                    if (event.key === "Enter") openFile(current().path);
                    else if (step)
                      setChosen(all[fileIndex() + step]?.path ?? chosen());
                    else return;
                    event.preventDefault();
                  }}
                >
                  {(item, index) => (
                    // biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/useFocusableInteractive: The list has the focus and handles the keys.
                    <div
                      id={rowId(index)}
                      role="option"
                      aria-selected={
                        current().path === item.path ? "true" : "false"
                      }
                      title={item.path}
                      class="flex h-full cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-foreground/[0.04] @lg:aria-selected:bg-foreground/[0.07]"
                      onClick={() => openFile(item.path)}
                    >
                      <span
                        class={[
                          "h-3.5 w-0.5 shrink-0 rounded-full",
                          accent[STATUS_LETTER[item.status]],
                        ]}
                      />
                      <span class="min-w-0 shrink truncate">
                        {fileName(item.path, IS_WINDOWS)}
                      </span>
                      <span class="min-w-0 flex-1 truncate text-[10.5px] text-muted-foreground">
                        {item.path.slice(
                          0,
                          -fileName(item.path, IS_WINDOWS).length - 1,
                        )}
                      </span>
                      <Show
                        when={!item.conflict}
                        fallback={
                          <span class="shrink-0 text-[10.5px] text-destructive">
                            Conflict
                          </span>
                        }
                      >
                        <Counts file={item} />
                      </Show>
                    </div>
                  )}
                </VirtualList>
                <Show when={page()!.truncated}>
                  <p class="shrink-0 px-3 py-1.5 text-[11px] text-muted-foreground">
                    There are more changed files than can be listed.
                  </p>
                </Show>
                <LeftOut paths={page()!.leftOut.map((item) => item.path)} />
              </div>
              <div
                class={[
                  "min-h-0 min-w-0 flex-1 flex-col @lg:flex",
                  fileOpen() ? "flex" : "hidden",
                ]}
              >
                <FileDiff
                  root={props.repoRoot}
                  workspace={props.workspace}
                  from={page()!.from}
                  to={page()!.to}
                  file={current()}
                  busy={busy()}
                  undone={(hunk) =>
                    undone().has(pieceKey(current().path)) ||
                    (hunk !== undefined &&
                      undone().has(pieceKey(current().path, hunk)))
                  }
                  onUndo={(hunk) => undoPiece(current(), hunk)}
                  draftKey={
                    draft()?.path === current().path ? draft()?.key : undefined
                  }
                  onComment={(next) => {
                    // What was typed already goes along to the new line.
                    setDraft(next);
                    queueMicrotask(() => commentBox?.focus());
                  }}
                  onBack={() => {
                    setFileOpen(false);
                    queueMicrotask(() => list?.focus({ preventScroll: true }));
                  }}
                />
                <Show when={draft()}>
                  <div class="flex shrink-0 flex-col gap-2 border-t border-border/60 p-2">
                    <Textarea
                      ref={(element) => {
                        commentBox = element;
                      }}
                      class="max-h-32"
                      aria-label="Comment"
                      placeholder={`Comment on ${fileName(draft()!.path, IS_WINDOWS)}, line ${draft()!.key.split(":")[1]}`}
                      value={comment()}
                      onInput={(event) => setComment(event.currentTarget.value)}
                      onKeyDown={(event) => {
                        if (
                          event.key === "Enter" &&
                          (event.ctrlKey || event.metaKey)
                        ) {
                          event.preventDefault();
                          void sendComment();
                        } else if (event.key === "Escape" && !comment().trim())
                          cancelComment();
                      }}
                    />
                    <div class="flex flex-wrap items-center justify-end gap-2">
                      <span class="min-w-full flex-1 @lg:min-w-32 text-[11px] text-muted-foreground">
                        <Show
                          when={receiver()}
                          fallback={(target() as { reason: string }).reason}
                        >
                          {(agent) =>
                            `Goes into ${displayAgent(turn()!.agent)}'s input${agent().title ? ` in “${agent().title}”` : ""}. You press Enter there.`
                          }
                        </Show>
                      </span>
                      <Button size="sm" variant="ghost" onClick={cancelComment}>
                        Cancel
                      </Button>
                      <CopyButton text={text()} />
                      <Show when={receiver()}>
                        <Button
                          size="sm"
                          disabled={busy() || !comment().trim()}
                          onClick={() => void sendComment()}
                        >
                          Put into {displayAgent(turn()!.agent)}
                        </Button>
                      </Show>
                    </div>
                  </div>
                </Show>
              </div>
            </div>
          )}
        </Match>
      </Switch>

      <Show when={goBack()} keyed>
        {(item) => (
          <RestoreDialog
            root={props.repoRoot}
            workspace={props.workspace}
            turn={item}
            onDismiss={() => setGoBack(undefined)}
            onConfirm={(tree) => restore(item.id, tree)}
          />
        )}
      </Show>
      <Show when={stopping()}>
        <AlertDialog
          title="Stop keeping agent turns?"
          description="This deletes the kept turns of this repository and the copies that let you take back an undo. Your files stay as they are."
          onDismiss={() => setStopping(false)}
        >
          <div class="flex justify-end gap-2">
            <Button
              size="sm"
              variant="outline"
              data-dialog-initial-focus
              onClick={() => setStopping(false)}
            >
              Cancel
            </Button>
            <Button
              size="sm"
              variant="destructive"
              onClick={() => void follow(false)}
            >
              Stop and delete
            </Button>
          </div>
        </AlertDialog>
      </Show>
    </div>
  );
}

function Strip(props: { alert?: boolean; children: Element }) {
  return (
    <div
      role={props.alert ? "alert" : "status"}
      class={[
        "flex shrink-0 items-center gap-2 border-b border-border/40 bg-muted/40 px-3 py-1.5 text-[11px]",
        props.alert ? "text-destructive" : "text-muted-foreground",
      ]}
    >
      {props.children}
    </div>
  );
}

function LeftOut(props: { paths: string[] }) {
  return (
    <Show when={props.paths.length}>
      <p
        class="shrink-0 px-3 py-1.5 text-[11px] text-muted-foreground"
        title={props.paths.join("\n")}
      >
        {countFiles(props.paths.length)} left out, too large or unreadable:{" "}
        {props.paths.slice(0, 3).join(", ")}
        {props.paths.length > 3 ? "…" : ""}
      </p>
    </Show>
  );
}
