import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { LoadingStatus } from "@/ui/loading-status";
import { Select } from "@/ui/select";
import { ToggleGroup, ToggleGroupItem } from "@/ui/toggle-group";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { createMinuteClock } from "../TaskRowModel";
import AddTask from "./AddTask";
import BoardColumn from "./BoardColumn";
import { followSpace } from "./boardFeed";
import { type BoardSend, type BoardSpace, createBoardRequests } from "./boardRequests";
import {
  type BoardCard,
  COLUMNS,
  type ColumnId,
  projectBoard,
  type SpaceBoard,
  shownSpaces,
} from "./boardState";

/** How long a card waits for its Space before it says that it did not open. */
const OPEN_MS = 8000;

/** The tasks of every Space with Agent orchestration on. */
export default function TaskBoard(props: {
  spaces: readonly BoardSpace[];
  /** The Space to start with; none starts with all. */
  spaceId?: string;
  /** The key of the Space on screen, once its tasks can be opened. */
  currentKey?: string;
  send: BoardSend;
  switchSpace: (spaceId: string) => void;
  openTask: (taskId: number) => void;
  close: () => void;
}) {
  const requests = createBoardRequests(untrack(() => props.send));
  const now = createMinuteClock();
  const [filter, setFilter] = createSignal(untrack(() => props.spaceId ?? ""));
  const [column, setColumn] = createSignal<ColumnId>("needs_you");
  const [adding, setAdding] = createSignal(false);
  const [boards, setBoards] = createSignal<Record<string, SpaceBoard | undefined>>({});
  const report = (key: string, board: SpaceBoard | undefined) =>
    setBoards((previous) => {
      const { [key]: _, ...others } = previous;
      return board ? { ...others, [key]: board } : others;
    });

  const spaces = createMemo(() => shownSpaces(props.spaces, filter()));
  const filtered = () => spaces().length === 1 && spaces()[0].spaceId === filter();
  const keys = createMemo(() => spaces().map((space) => space.key), {
    equals: (a, b) => a.join() === b.join(),
  });
  // In the order of the Spaces, and only those that may still be shown.
  const read = createMemo(() =>
    keys().flatMap((key) => {
      const board = boards()[key];
      return board ? [board] : [];
    }),
  );
  const columns = createMemo(() => projectBoard(read()));
  const total = () => COLUMNS.reduce((sum, { id }) => sum + columns()[id].length, 0);
  const loading = () =>
    keys().some((key) => !boards()[key]?.reply && !boards()[key]?.problem);
  const failed = () => read().filter((board) => board.problem === "failed");
  const denied = () =>
    read().length > 0 && read().every((board) => board.problem === "denied");
  const addable = createMemo(() =>
    read().flatMap((board) => (board.reply?.canAdd ? [board.space] : [])),
  );

  const [opening, setOpening] = createSignal<BoardCard>();
  const [notOpened, setNotOpened] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  function open(card: BoardCard) {
    clearTimeout(timer);
    setNotOpened(false);
    setOpening(card);
    if (card.space.key === props.currentKey) return;
    timer = setTimeout(() => {
      setOpening(undefined);
      setNotOpened(true);
    }, OPEN_MS);
    props.switchSpace(card.space.spaceId);
  }
  createEffect(
    () => {
      const card = opening();
      return card?.space.key === props.currentKey ? card : undefined;
    },
    (card) => {
      if (!card) return;
      clearTimeout(timer);
      // The page closes its side panel when the Space changes, in this turn.
      setTimeout(() => {
        props.openTask(card.task.id);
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
          const space = untrack(() => spaces().find((item) => item.key === key));
          if (space) followSpace(space, requests.read, report);
          return null;
        }}
      </For>
      <Show
        when={props.spaces.length}
        fallback={<p class="text-koma-dim">Agent orchestration is off in every Space.</p>}
      >
        <div class="flex min-w-0 flex-wrap items-center gap-2">
          <Select
            label="Show"
            class="min-w-0 max-w-[60%]"
            value={filtered() ? filter() : ""}
            options={[
              { value: "", label: "All Spaces" },
              ...props.spaces.map((space) => ({
                value: space.spaceId,
                label: space.name,
              })),
            ]}
            onChange={setFilter}
          />
          <Show when={filtered() && props.spaces.length > 1}>
            <Button size="sm" variant="ghost" onClick={() => setFilter("")}>
              All Spaces
            </Button>
          </Show>
          <Show when={addable().length && !adding()}>
            <Button size="sm" class="ml-auto" onClick={() => setAdding(true)}>
              Add task
            </Button>
          </Show>
        </div>
        <Show when={adding()}>
          <AddTask
            choose={spaces().length > 1}
            spaces={addable()}
            add={requests.add}
            onAdded={(space, reply) => boards()[space.key]?.adopt(reply)}
            close={() => setAdding(false)}
          />
        </Show>
        <Show when={notOpened()}>
          <p role="alert" class="text-destructive">
            That Space did not open. Try again.
          </p>
        </Show>
        <For each={failed()} keyed={(board) => board.space.key}>
          {(board) => (
            <div role="alert" class="flex min-w-0 flex-wrap items-center gap-2 text-destructive">
              <span class="min-w-0 break-words">
                {board().reply
                  ? `The tasks of ${board().space.name} may be out of date.`
                  : `The tasks of ${board().space.name} could not be read.`}
              </span>
              <Button size="sm" variant="outline" onClick={() => board().refresh()}>
                Try again
              </Button>
            </div>
          )}
        </For>
        <Show when={loading()}>
          <LoadingStatus label="Loading tasks" shape={total() ? undefined : "list"} />
        </Show>
        <Show when={denied()}>
          <p role="status" class="text-koma-dim">
            This device may not see these tasks. Allow it in Settings on the computer running Tyller.
          </p>
        </Show>
        <Show when={!loading() && !denied() && !failed().length && !total()}>
          <p role="status" class="text-koma-dim">
            No tasks yet.
          </p>
        </Show>
        <Show when={total()}>
          <ToggleGroup
            type="single"
            aria-label="Column"
            class="w-full md:hidden"
            value={column()}
            onValueChange={(value) => value && setColumn(value as ColumnId)}
          >
            <For each={COLUMNS}>
              {(item) => (
                <ToggleGroupItem value={item.id} class="min-w-0 flex-1 px-1">
                  {item.label}{" "}
                  <span class="tabular-nums">{columns()[item.id].length}</span>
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
                  current={column() === item.id}
                  showSpace={spaces().length > 1}
                  opening={opening()?.key}
                  now={now()}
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
