import { useStateStreamToken } from "@/core/state";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { LoadingStatus } from "@/ui/loading-status";
import { ToggleGroup, ToggleGroupItem } from "@/ui/toggle-group";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Loading,
  lazy,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { SuggestionList } from "../SuggestionList";
import type { Suggestion } from "../taskSuggestions";
import AddTask from "./AddTask";
import BoardColumn from "./BoardColumn";
import { followSpace } from "./boardFeed";
import { createBoardOlder } from "./boardOlder";
import { type BoardReply, type BoardSend, type BoardSpace, createBoardRequests } from "./boardRequests";
import {
  type BoardCard,
  type BoardView,
  COLUMNS,
  type ColumnId,
  projectBoard,
  type SpaceBoard,
  scopeText,
  suggestTasks,
} from "./boardState";
import { CleanupNotice } from "./CleanupNotice";
import SpaceTiles from "./SpaceTiles";

const CleanupDialog = lazy(() => import("./CleanupDialog"));
const TransferDialog = lazy(() => import("./TransferDialog"));

/** How long a card waits for its Space before it says that it did not open. */
const OPEN_MS = 8000;
const NOT_OPENED = "That task did not open. Try again.";

/** The tasks of every Space with Agent orchestration on. */
export default function TaskBoard(props: {
  spaces: readonly BoardSpace[];
  /** The names of the Spaces with orchestration off. */
  off: readonly string[];
  /** A paired browser: it may not see every Space, so unread ones stay unnamed. */
  paired: boolean;
  /** The Space to start with; none starts as the board was left. */
  spaceId?: string;
  /** Kept by the page while the board is closed. */
  view: BoardView;
  /** The key of the Space on screen, once its tasks can be opened. */
  currentKey?: string;
  send: BoardSend;
  switchSpace: (spaceId: string) => void;
  /** Brings the window of a Space to the front. */
  showWindow: (spaceId: string) => Promise<unknown>;
  openTask: (taskId: number, key: string) => void;
  close: () => void;
}) {
  const requests = createBoardRequests(untrack(() => props.send));
  const view = untrack(() => props.view);
  untrack(() => {
    const from = view.returning ? view.filter : (props.spaceId ?? view.filter);
    if (from !== view.filter) view.lists = {};
    view.filter = from;
    view.returning = false;
  });
  view.lists ??= {};
  const lists = view.lists;
  const listView = (id: ColumnId) => {
    lists[id] ??= { limit: 0, top: 0 };
    return lists[id];
  };
  // The one clock of the board. Ages only follow its minutes.
  const [now, setNow] = createSignal(Date.now());
  const clock = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(clock));
  const minute = createMemo(() => Math.floor(now() / 60_000) * 60_000);
  const [filter, setFilter] = createSignal(view.filter ?? "");
  const [picked, setPicked] = createSignal(view.column);
  const [adding, setAdding] = createSignal(false);
  const [dialog, setDialog] = createSignal<"transfer" | "cleanup">();
  const [boards, setBoards] = createSignal<Record<string, SpaceBoard | undefined>>({});
  const report = (key: string, board: SpaceBoard | undefined) =>
    setBoards((previous) => {
      const { [key]: _, ...others } = previous;
      return board ? { ...others, [key]: board } : others;
    });

  const older = createBoardOlder(boards, requests.older);
  const keys = createMemo(() => props.spaces.map((space) => space.key), {
    equals: (a, b) => a.join() === b.join(),
  });
  // Only Spaces that may still be shown, under the name they have now.
  const all = createMemo(() =>
    props.spaces.map((space) => older.withOlder({ ...boards()[space.key], space })),
  );
  const readable = createMemo(() => all().filter((board) => board.reply?.enabled));
  /** Empty when the chosen Space is gone, which shows all. */
  const chosen = () =>
    props.spaces.some((space) => space.spaceId === filter()) ? filter() : "";
  const shown = createMemo(() =>
    chosen() ? all().filter((board) => board.space.spaceId === chosen()) : all(),
  );
  const columns = createMemo(() => projectBoard(shown()));
  const olderDone = createMemo(() => older.more(shown()));
  const column = () =>
    picked() ?? (columns().needs_you.length ? "needs_you" : "working");
  const total = () => COLUMNS.reduce((sum, { id }) => sum + columns()[id].length, 0);
  const loading = () => shown().some((board) => !board.reply && !board.problem);
  const failed = () => all().filter((board) => board.problem === "failed");
  const denied = () =>
    shown().length > 0 && shown().every((board) => board.problem === "denied");
  const unsaved = () => all().filter((board) => board.reply?.unsaved);
  const addable = createMemo(() =>
    readable().flatMap((board) => (board.reply?.canAdd ? [board.space] : [])),
  );
  const announced = () =>
    shown().filter(({ reply }) => reply?.canAdd && reply.cleanupAt);
  const names = (of: readonly { space: BoardSpace }[]) =>
    of.map((board) => board.space.name).join(", ");
  const failedText = () => {
    const old = failed().filter((board) => board.reply);
    const unread = failed().filter((board) => !board.reply);
    const some = unread.length === 1 ? "a Space" : `${unread.length} Spaces`;
    return [
      old.length && `The tasks of ${names(old)} may be out of date.`,
      unread.length &&
        `The tasks of ${props.paired ? some : names(unread)} could not be read.`,
    ]
      .filter(Boolean)
      .join(" ");
  };
  const refreshAll = () => {
    for (const board of Object.values(boards())) board?.refresh();
  };

  // A new connection may have missed a change that left no higher revision.
  const token = useStateStreamToken();
  let connection = untrack(token);
  // Replies from before the connection was lost: Tyller may have restarted since.
  const [stale, setStale] = createSignal<ReadonlySet<BoardReply | undefined>>(new Set());
  createEffect(token, (next) => {
    if (next === connection) return;
    if (connection) setStale(new Set(Object.values(untrack(boards)).map((board) => board?.reply)));
    if (!next) return;
    if (connection) refreshAll();
    connection = next;
  });

  const suggested = createMemo(() =>
    suggestTasks(
      shown().filter((board) => !board.problem && !stale().has(board.reply)),
      minute(),
    ),
  );
  function openSuggestion({ space: spaceId, task: { id } }: Suggestion) {
    const board = shown().find(({ space }) => space.spaceId === spaceId);
    const task = board?.reply?.tasks.find((item) => item.id === id);
    if (board && task) open({ key: `${board.space.key}:${id}`, space: board.space, task });
  }

  const [opening, setOpening] = createSignal<BoardCard>();
  const [notice, setNotice] = createSignal("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let deferred: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  function stopOpening(text = "") {
    clearTimeout(timer);
    clearTimeout(deferred);
    setOpening(undefined);
    setNotice(text);
  }
  onCleanup(() => {
    disposed = true;
    clearTimeout(timer);
    clearTimeout(deferred);
  });
  function choose(spaceId: string) {
    stopOpening();
    view.filter = spaceId;
    setFilter(spaceId);
  }
  async function showWindow({ name, spaceId, window }: BoardSpace) {
    const elsewhere = `${name} is shown in another window. Open the task there.`;
    // Only a window of its own can be brought to the front from here.
    if (!window?.startsWith("space-")) return setNotice(elsewhere);
    let text = `The window of ${name} is in front. Open the task there.`;
    try {
      await props.showWindow(spaceId);
    } catch {
      text = elsewhere;
    }
    if (!disposed) setNotice(text);
  }
  function open(card: BoardCard) {
    stopOpening();
    if (card.space.window) {
      void showWindow(card.space);
      return;
    }
    setOpening(card);
    timer = setTimeout(() => stopOpening(NOT_OPENED), OPEN_MS);
    if (card.space.key !== props.currentKey) props.switchSpace(card.space.spaceId);
  }
  const arrived = (card?: BoardCard) =>
    card && card.space.key === props.currentKey ? card : undefined;
  createEffect(
    () => arrived(opening()),
    (card) => {
      clearTimeout(deferred);
      if (!card) return;
      // The page closes its side panel when the Space changes, in this turn.
      deferred = setTimeout(() => {
        // By now another Space can be on screen, with its own task of this number.
        if (opening() !== card || !arrived(card)) return;
        const { id, revision } = card.task;
        const board = all().find(({ space }) => space.key === card.space.key);
        const task = board?.reply?.tasks.find((item) => item.id === id);
        // A lower revision is another task: the list was started again.
        if (!task || task.revision < revision) return stopOpening(NOT_OPENED);
        view.returning = true;
        props.openTask(id, card.space.key);
        props.close();
      });
    },
  );

  return (
    <Dialog
      title="Board"
      titleClass="leading-7"
      onDismiss={() => props.close()}
      onEscapeKeyDown={(event) => {
        if (!adding()) return;
        event.preventDefault();
        setAdding(false);
      }}
      class="flex h-[calc(100dvh-2rem)] flex-col [font-family:system-ui,sans-serif] gap-3 p-4 max-md:h-dvh max-md:max-h-dvh max-md:max-w-full max-md:rounded-none max-md:p-3 sm:max-w-[1180px]"
    >
      <For each={keys()}>
        {(key) => {
          const space = untrack(() => props.spaces.find((item) => item.key === key));
          if (space) {
            followSpace(space, requests.read, report);
            older.follow(space);
          }
          return null;
        }}
      </For>
      <Show
        when={props.spaces.length}
        fallback={<p class="text-koma-dim">Agent orchestration is off in every Space.</p>}
      >
        <Show when={readable().length}>
          <SpaceTiles
            boards={readable()}
            filter={chosen()}
            now={now()}
            choose={choose}
          />
        </Show>
        <div class="flex min-w-0 flex-wrap items-center gap-2">
          <p class="min-w-0 flex-1 basis-60 text-[11px] break-words text-koma-dim tabular-nums">
            {scopeText(all(), props.off, props.paired)}
          </p>
          <Show when={shown().some((board) => board.reply?.enabled)}>
            <Button size="sm" variant="ghost" onClick={() => setDialog("transfer")}>
              Export or import
            </Button>
          </Show>
          <Show when={shown().some((board) => board.reply?.canAdd)}>
            <Button size="sm" variant="ghost" onClick={() => setDialog("cleanup")}>
              Clean up
            </Button>
          </Show>
          <Show when={shown().some((board) => board.reply?.canAdd) && !adding()}>
            <Button size="sm" onClick={() => setAdding(true)}>
              Add task
            </Button>
          </Show>
        </div>
        <Show when={dialog() === "transfer"}>
          <Loading>
            <TransferDialog
              spaces={shown().flatMap((board) => (board.reply?.enabled ? [board.space] : []))}
              unread={shown().filter((board) => !board.reply).length}
              addable={addable()}
              requests={requests}
              close={() => setDialog(undefined)}
            />
          </Loading>
        </Show>
        <Show when={dialog() === "cleanup"}>
          <Loading>
            <CleanupDialog
              spaces={shown().flatMap((board) => (board.reply?.canAdd ? [board.space] : []))}
              leftOut={shown().flatMap(({ reply, space }) =>
                reply?.enabled && !reply.canAdd ? [space.name] : [],
              )}
              requests={requests}
              close={() => setDialog(undefined)}
            />
          </Loading>
        </Show>
        <Show when={announced().length}>
          <CleanupNotice
            at={Math.min(...announced().map((board) => board.reply?.cleanupAt ?? Infinity))}
            names={names(announced())}
            review={() => setDialog("cleanup")}
          />
        </Show>
        <Show when={adding()}>
          <AddTask
            spaceId={chosen() || (props.spaces.length === 1 ? props.spaces[0].spaceId : "")}
            spaces={addable()}
            add={requests.add}
            onAdded={(space, reply) => boards()[space.key]?.adopt(reply)}
            close={() => setAdding(false)}
          />
        </Show>
        <Show when={notice()}>
          <p role="alert">{notice()}</p>
        </Show>
        <Show when={unsaved().length}>
          <p role="alert" class="break-words text-destructive">
            The last changes in {names(unsaved())} are not saved yet. Tyller keeps trying. Check the disk.
          </p>
        </Show>
        <Show when={failed().length}>
          <div role="alert" class="flex min-w-0 flex-wrap items-center gap-2 text-destructive">
            <span class="min-w-0 break-words">{failedText()}</span>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                for (const { space } of failed()) boards()[space.key]?.refresh();
              }}
            >
              Try again
            </Button>
          </div>
        </Show>
        {/* With cards on screen, the line above counts what still loads. */}
        <Show when={loading() && !total()}>
          <LoadingStatus label="Loading tasks" shape="list" />
        </Show>
        <Show when={denied()}>
          <p role="status" class="text-koma-dim">
            This device may not see these tasks. Allow it in Settings on the computer running Tyller.
          </p>
        </Show>
        <Show when={!loading() && !denied() && !shown().some((board) => board.problem) && !total()}>
          <p role="status" class="text-koma-dim">
            No tasks yet.
          </p>
        </Show>
        <SuggestionList
          inline
          ranked={suggested()}
          spaceName={(id) =>
            shown().length > 1
              ? shown().find(({ space }) => space.spaceId === id)?.space.name
              : undefined
          }
          onOpen={openSuggestion}
        />
        <Show when={total()}>
          <ToggleGroup
            type="single"
            aria-label="Column"
            class="w-full md:hidden"
            value={column()}
            onValueChange={(value) => {
              if (!value) return;
              view.column = value as ColumnId;
              setPicked(view.column);
            }}
          >
            <For each={COLUMNS}>
              {(item) => (
                <ToggleGroupItem value={item.id} class="min-w-0 flex-1 px-1">
                  {item.label}{" "}
                  <span class="tabular-nums">
                    {columns()[item.id].length}
                    {item.id === "done" && olderDone() ? "+" : ""}
                  </span>
                </ToggleGroupItem>
              )}
            </For>
          </ToggleGroup>
          <div class="grid min-h-0 flex-1 gap-2 md:grid-cols-4">
            <For each={COLUMNS}>
              {(item) => (
                <BoardColumn
                  column={item}
                  cards={columns()[item.id]}
                  older={item.id === "done" ? olderDone() : undefined}
                  current={column() === item.id}
                  showSpace={shown().length > 1}
                  opening={opening()?.key}
                  now={now()}
                  minute={minute()}
                  view={listView(item.id)}
                  ready={!loading()}
                  open={open}
                />
              )}
            </For>
          </div>
        </Show>
      </Show>
    </Dialog>
  );
}
