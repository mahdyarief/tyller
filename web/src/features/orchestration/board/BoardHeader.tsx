import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { IconButton } from "@/ui/icon-button";
import {
  Cancel01Icon,
  PlusSignIcon,
  Refresh01Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, Show } from "solid-js";
import { formatTaskTime } from "../TaskRowModel";
import { BoardActions, SpaceFilter } from "./BoardMenus";
import { coordinatorText, countTasks, type Shown } from "./boardState";

export default function BoardHeader(props: {
  all: readonly Shown[];
  readable: readonly Shown[];
  shown: readonly Shown[];
  filter: string;
  choose: (id: string) => void;
  now: number;
  minute: number;
  adding: boolean;
  add: () => void;
  addRef: (button: HTMLButtonElement) => void;
  manage: (dialog: "transfer" | "cleanup") => void;
  refresh: () => void;
  close: () => void;
}) {
  const count = createMemo(() => countTasks(props.shown));
  const selected = () =>
    props.readable.find(({ space }) => space.spaceId === props.filter);
  const single = () => props.all.length === 1;
  const current = () => (single() ? props.readable[0] : selected());
  const label = () =>
    current()?.space.name ?? (props.filter ? "Select Space" : "All Spaces");
  const updated = createMemo(() =>
    Math.max(0, ...props.shown.map((board) => board.readAt ?? 0)),
  );
  const canAdd = () => props.shown.some(({ reply }) => reply?.canAdd);
  const coordinator = () => current()?.reply?.coordinator;
  const busy = () => coordinator()?.state !== "idle" || coordinator()?.terminal;
  const visible = () => props.shown.some(({ reply }) => reply?.enabled);
  return (
    <header class="flex min-w-0 shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-koma-border px-3 py-1 md:px-4 md:py-2.5">
      <span aria-hidden="true" class="text-base font-bold">
        Board
      </span>
      <Show when={props.readable.length}>
        <div class="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-1 text-xs text-koma-dim max-md:order-last max-md:basis-full">
          <Show
            when={!single()}
            fallback={
              <span class="min-w-0 py-1.5 text-sm font-semibold text-koma-fg">
                {label()}
              </span>
            }
          >
            <SpaceFilter
              boards={props.readable}
              filter={props.filter}
              label={label()}
              now={props.now}
              choose={props.choose}
            />
          </Show>
          <Show when={visible()}>
            <p class="flex min-w-0 flex-wrap items-baseline gap-x-2 tabular-nums">
              <span>
                {count().running} active{" "}
                {count().running === 1 ? "run" : "runs"}
              </span>
              <Show when={count().needsYou}>
                <span class="font-semibold text-(--board-decision) max-md:sr-only">
                  {count().needsYou} {count().needsYou === 1 ? "needs" : "need"}{" "}
                  you
                </span>
              </Show>
              <Show when={updated()}>
                <time datetime={new Date(updated()).toISOString()}>
                  · Updated {formatTaskTime(updated(), props.minute, false)}
                </time>
              </Show>
              <Show when={current()?.space.window}>
                <span>Other window</span>
              </Show>
              <Show when={busy() && coordinator()}>
                {(info) => (
                  <span>Coordinator {coordinatorText(info(), props.now)}</span>
                )}
              </Show>
            </p>
          </Show>
        </div>
      </Show>
      <div class="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-1">
        <Show when={props.all.length}>
          <IconButton
            label="Refresh"
            icon={Refresh01Icon}
            onClick={() => props.refresh()}
          />
        </Show>
        <Show when={canAdd() && !props.adding}>
          <Button
            ref={props.addRef}
            class="h-auto min-h-7 py-1 whitespace-normal"
            onClick={() => props.add()}
          >
            <Icon icon={PlusSignIcon} aria-hidden="true" /> Add task
          </Button>
        </Show>
        <Show when={visible()}>
          <BoardActions
            canAdd={canAdd()}
            idle={!!coordinator() && !busy()}
            manage={props.manage}
          />
        </Show>
        <IconButton
          label="Close"
          icon={Cancel01Icon}
          onClick={() => props.close()}
        />
      </div>
    </header>
  );
}
