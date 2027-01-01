import { useStateStreamToken } from "@/core/state";
import { useNarrowViewport } from "@/core/useNarrowViewport";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { LoadingStatus } from "@/ui/loading-status";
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
import type { Suggestion } from "../taskSuggestionModel";
import AddTask from "./AddTask";
import BoardColumn from "./BoardColumn";
import BoardHeader from "./BoardHeader";
import BoardTabs from "./BoardTabs";
import { followSpace } from "./boardFeed";
import { createBoardOlder } from "./boardOlder";
import {
  type BoardReply,
  type BoardSend,
  type BoardSpace,
  createBoardRequests,
} from "./boardRequests";
import {
  type BoardCard,
  type BoardView,
  COLUMNS,
  type ColumnId,
  PAGE,
  projectBoard,
  type SpaceBoard,
  scopeText,
  suggestTasks,
} from "./boardState";
import { CleanupNotice } from "./CleanupNotice";
import "./board.css";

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
  const narrow = useNarrowViewport();
  const [limits, setLimits] = createSignal<Partial<Record<ColumnId, number>>>(
    {},
  );
  const [adding, setAdding] = createSignal(false);
  const [dialog, setDialog] = createSignal<"transfer" | "cleanup">();
  const [boards, setBoards] = createSignal<
    Record<string, SpaceBoard | undefined>
  >({});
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
    props.spaces.map((space) =>
      older.withOlder({ ...boards()[space.key], space }),
    ),
  );
  const readable = createMemo(() =>
    all().filter((board) => board.reply?.enabled),
  );
  /** Empty when the chosen Space is gone, which shows all. */
  const chosen = () =>
    props.spaces.some((space) => space.spaceId === filter()) ? filter() : "";
  const shown = createMemo(() =>
    chosen()
      ? all().filter((board) => board.space.spaceId === chosen())
      : all(),
  );
  const columns = createMemo(() => projectBoard(shown()));
  const olderDone = createMemo(() => older.more(shown()));
  const column = () => picked() ?? "working";
  const total = () =>
    COLUMNS.reduce((sum, { id }) => sum + columns()[id].length, 0);
  // Choose once when the first cards arrive. Later requests only change the count.
  createEffect(
    () => {
      if (picked() || !total()) return;
      return columns().needs_you.length ? "needs_you" : "working";
    },
    (first) => {
      if (first) setPicked(first);
    },
  );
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
    for (const board of Object.values(untrack(boards))) board?.refresh();
  };

  // A new connection may have missed a change that left no higher revision.
  const token = useStateStreamToken();
  let connection = untrack(token);
  // Replies from before the connection was lost: Tyller may have restarted since.
  const [stale, setStale] = createSignal<ReadonlySet<BoardReply | undefined>>(
    new Set(),
  );
  createEffect(token, (next) => {
    if (next === connection) return;
    if (connection)
      setStale(
        new Set(Object.values(untrack(boards)).map((board) => board?.reply)),
      );
    if (!next) return;
    if (connection) refreshAll();
    connection = next;
  });

  // withOlder may copy a reply. Check the original feed object for freshness.
  const outdated = (key: string) => {
    const board = boards()[key];
    return !!board?.problem || stale().has(board?.reply);
  };
  const suggested = createMemo(() =>
    suggestTasks(
      shown().filter((board) => !outdated(board.space.key)),
      minute(),
    ),
  );
  const obscured = (id: ColumnId) => narrow() && column() !== id;
  const covered = createMemo(() => {
    const cards = COLUMNS.flatMap(({ id }) => {
      if (obscured(id)) return [];
      const limit = limits()[id] ?? (listView(id).limit || PAGE);
      return columns()[id].slice(0, limit);
    });
    return new Set(
      cards.map(({ space, task }) => `${space.spaceId}:${task.id}`),
    );
  });
  const suggestions = () => (
    <SuggestionList
      inline={!narrow()}
      ranked={suggested()}
      covered={({ space, task }) => covered().has(`${space}:${task.id}`)}
      spaceName={(id) =>
        shown().length > 1
          ? shown().find(({ space }) => space.spaceId === id)?.space.name
          : undefined
      }
      onOpen={openSuggestion}
    />
  );
  function openSuggestion({ space: spaceId, task: { id } }: Suggestion) {
    const board = shown().find(({ space }) => space.spaceId === spaceId);
    const task = board?.reply?.tasks.find((item) => item.id === id);
    if (board && task)
      open({ key: `${board.space.key}:${id}`, space: board.space, task });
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
    if (card.space.key !== props.currentKey)
      props.switchSpace(card.space.spaceId);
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

  let addTrigger: HTMLButtonElement | undefined;
  const closeForm = () => {
    setAdding(false);
    queueMicrotask(() => addTrigger?.focus());
  };

  return (
    <Dialog
      title="Board"
      hideHeader
      showCloseButton={false}
      onDismiss={() => props.close()}
      onEscapeKeyDown={(event) => {
        if (!adding()) return;
        event.preventDefault();
        closeForm();
      }}
      class="task-board flex h-[calc(100dvh-2rem)] flex-col gap-0 p-0 max-md:h-dvh max-md:max-h-dvh max-md:max-w-full max-md:rounded-none sm:max-w-[1180px]"
    >
      <For each={keys()}>
        {(key) => {
          const space = untrack(() =>
            props.spaces.find((item) => item.key === key),
          );
          if (space) {
            followSpace(space, requests.read, report);
            older.follow(space);
          }
          return null;
        }}
      </For>
      <BoardHeader
        all={all()}
        readable={readable()}
        shown={shown()}
        filter={chosen()}
        choose={choose}
        now={now()}
        minute={minute()}
        adding={adding()}
        addRef={(button) => {
          addTrigger = button;
        }}
        add={() => setAdding(true)}
        manage={setDialog}
        refresh={refreshAll}
        close={props.close}
      />
      <Show
        when={props.spaces.length}
        fallback={
          <p class="text-koma-dim">
            Agent orchestration is off in every Space.
          </p>
        }
      >
        <Show when={props.off.length || readable().length !== all().length}>
          <p class="text-xs text-koma-dim">
            {scopeText(all(), props.off, props.paired)}
          </p>
        </Show>
        <Show when={dialog() === "transfer"}>
          <Loading>
            <TransferDialog
              spaces={shown().flatMap((board) =>
                board.reply?.enabled ? [board.space] : [],
              )}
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
              spaces={shown().flatMap((board) =>
                board.reply?.canAdd ? [board.space] : [],
              )}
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
            at={Math.min(
              ...announced().map((board) => board.reply?.cleanupAt ?? Infinity),
            )}
            names={names(announced())}
            review={() => setDialog("cleanup")}
          />
        </Show>
        <Show when={adding()}>
          <AddTask
            spaceId={
              chosen() ||
              (props.spaces.length === 1 ? props.spaces[0].spaceId : "")
            }
            spaces={addable()}
            add={requests.add}
            onAdded={(space, reply) => boards()[space.key]?.adopt(reply)}
            close={closeForm}
          />
        </Show>
        <Show when={notice()}>
          <p role="alert">{notice()}</p>
        </Show>
        <Show when={unsaved().length}>
          <p role="alert" class="break-words text-destructive">
            The last changes in {names(unsaved())} are not saved yet. Tyller
            keeps trying. Check the disk.
          </p>
        </Show>
        <Show when={failed().length}>
          <div
            role="alert"
            class="flex min-w-0 flex-wrap items-center gap-2 text-destructive"
          >
            <span class="min-w-0 break-words">{failedText()}</span>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                for (const { space } of failed())
                  boards()[space.key]?.refresh();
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
            This device may not see these tasks. Allow it in Settings on the
            computer running Tyller.
          </p>
        </Show>
        <Show
          when={
            !loading() &&
            !denied() &&
            !shown().some((board) => board.problem) &&
            !total()
          }
        >
          <p role="status" class="text-koma-dim">
            No tasks yet.
          </p>
        </Show>
        <Show when={total()}>
          <BoardTabs
            column={column()}
            columns={columns()}
            older={!!olderDone()}
            pick={(id) => {
              view.column = id;
              setPicked(id);
            }}
          />
          <div class="grid min-h-36 flex-1 grid-rows-1 gap-3 grid-cols-4 p-3.5 max-md:grid-cols-none max-md:px-2.5 max-md:py-2">
            <For each={COLUMNS}>
              {(item) => (
                <BoardColumn
                  column={item}
                  cards={columns()[item.id]}
                  older={item.id === "done" ? olderDone() : undefined}
                  current={column() === item.id}
                  showSpace={shown().length > 1}
                  opening={opening()?.key}
                  onVisible={view.onVisible}
                  obscured={!!dialog() || adding() || obscured(item.id)}
                  outdated={outdated}
                  now={now()}
                  minute={minute()}
                  view={listView(item.id)}
                  onLimit={(limit) =>
                    setLimits((old) => ({ ...old, [item.id]: limit }))
                  }
                  footer={() =>
                    narrow() && column() === item.id && suggestions()
                  }
                  ready={!loading()}
                  open={open}
                />
              )}
            </For>
          </div>
          <Show when={!narrow()}>{suggestions()}</Show>
        </Show>
      </Show>
    </Dialog>
  );
}
