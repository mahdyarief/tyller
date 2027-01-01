import { IS_WINDOWS } from "@/core/platform";
import { displayAgent } from "@/features/agents/lib/format";
import { accent, fileName } from "@/features/source-control/ChangedFileRow";
import { Button } from "@/ui/button";
import { CopyButton } from "@/ui/copy-button";
import { AlertDialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { MenuActions } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { Select } from "@/ui/select";
import { Spinner } from "@/ui/spinner";
import { Textarea } from "@/ui/textarea";
import { VirtualList } from "@/ui/virtual-list/virtual-list";
import {
  Cancel01Icon,
  MoreHorizontalIcon,
  Refresh01Icon,
} from "@hugeicons/core-free-icons";
import { For, Match, Show, Switch } from "solid-js";
import { Counts, FileDiff } from "./FileDiff";
import { gaveUpText, STATUS_LETTER, turnLabel } from "./model";
import { RestoreDialog } from "./RestoreDialog";
import type { ReviewPaneProps } from "./reviewState";
import { createLocalReview } from "./reviewState";

const VIEWS = [
  ["turn", "Turn", "What one agent turn changed"],
  ["new", "New", "Everything since you last marked it reviewed"],
  ["uncommitted", "Uncommitted", "Everything not committed yet"],
  ["branch", "Branch", "Everything this branch changed"],
] as const;

import { LeftOut, Strip } from "./ReviewNotices";

export function LocalReviewPane(props: ReviewPaneProps) {
  const reviewState: ReturnType<typeof createLocalReview> = createLocalReview(props);
  const { page, turns, show, loading, load, menu, turn, about, busy, setGoBack, markReviewed, notice, takeBack, setNotice, follow, behind, problem, empty, file, fileOpen, rowId, fileIndex, openFile, setChosen, chosen, undone, pieceKey, undoPiece, draft, setDraft, setFileOpen, comment, setComment, sendComment, cancelComment, receiver, target, text, goBack, restore, stopping, setStopping } = reviewState;

  return (
    <div
      ref={reviewState.pane}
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
                    reviewState.list = element;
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
                    queueMicrotask(() => reviewState.commentBox?.focus());
                  }}
                  onBack={() => {
                    setFileOpen(false);
                    queueMicrotask(() => reviewState.list?.focus({ preventScroll: true }));
                  }}
                />
                <Show when={draft()}>
                  <div class="flex shrink-0 flex-col gap-2 border-t border-border/60 p-2">
                    <Textarea
                      ref={(element) => {
                        reviewState.commentBox = element;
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
