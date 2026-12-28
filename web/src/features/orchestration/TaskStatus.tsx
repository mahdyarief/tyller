import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import {
  CancelCircleIcon,
  CheckmarkCircle02Icon,
  CircleIcon,
  Loading03Icon,
  MinusSignCircleIcon,
} from "@hugeicons/core-free-icons";
import { createEffect, For } from "solid-js";
import { TaskPill } from "./TaskPill";
import type { TaskItem, TaskStatus } from "./WorkerPanel";

export const TASK_STATUS_ORDER: TaskStatus[] = [
  "planned",
  "in_progress",
  "waiting",
  "needs_you",
  "done",
  "canceled",
];

export const TASK_STATUS_LABEL: Record<TaskStatus, string> = {
  planned: "Planned",
  in_progress: "In progress",
  waiting: "Waiting",
  needs_you: "Needs you",
  done: "Done",
  canceled: "Canceled",
};

const ICONS = {
  planned: CircleIcon,
  in_progress: Loading03Icon,
  waiting: MinusSignCircleIcon,
  needs_you: CircleIcon,
  done: CheckmarkCircle02Icon,
  canceled: CancelCircleIcon,
} as const;

const COLORS: Record<TaskStatus, string> = {
  planned: "text-koma-dim [stroke-dasharray:3_3]",
  in_progress: "text-amber-600 dark:text-amber-400",
  waiting: "text-koma-dim",
  needs_you: "text-amber-600 dark:text-amber-400",
  done: "text-koma-accent",
  canceled: "text-koma-dim",
};

export function statusLabel(status: TaskStatus) {
  return TASK_STATUS_LABEL[status] ?? status;
}

export function StatusIcon(props: { status: TaskStatus }) {
  return (
    <Icon
      icon={ICONS[props.status] ?? CircleIcon}
      size={16}
      strokeWidth={1.5}
      data-status={props.status}
      class={`shrink-0 ${COLORS[props.status] ?? "text-koma-dim"} ${
        props.status === "needs_you" ? "fill-current" : ""
      }`}
    />
  );
}

export function MenuOpenWatcher(props: {
  open: () => boolean;
  onChange?: (open: boolean) => void;
}) {
  createEffect(props.open, (open) => {
    props.onChange?.(open);
  });
  return null;
}

export function StatusText(props: { status: TaskStatus; label?: string }) {
  return (
    <span data-status={props.status}>
      <TaskPill label={props.label ?? statusLabel(props.status)} />
    </span>
  );
}

export default function StatusMenu(props: {
  task: TaskItem;
  pill?: string;
  disabled?: boolean;
  /** Why choosing Canceled is not possible, when it is not. */
  cancelBlocked?: string;
  onPick: (status: TaskStatus) => void;
  onOpenChange?: (open: boolean) => void;
}) {
  const label = () => statusLabel(props.task.status);
  const title = () => props.task.title;
  return (
    <DropdownMenu
      class="w-[190px]"
      label="Status"
      align="start"
      trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
        <>
          <MenuOpenWatcher open={open} onChange={props.onOpenChange} />
          <Button
            id={triggerId}
            variant="ghost"
            size="sm"
            class="px-0 max-sm:pointer-coarse:min-h-11 max-sm:pointer-coarse:items-start max-sm:pointer-coarse:pt-0.5"
            aria-haspopup="menu"
            aria-expanded={open() ? "true" : "false"}
            aria-controls={open() ? id : undefined}
            aria-label={`Status: ${label()}. Change status of ${title()}`}
            title={`Status: ${label()}`}
            disabled={props.disabled}
            onClick={toggle}
            onKeyDown={onKeyDown}
          >
            <StatusText status={props.task.status} label={props.pill} />
          </Button>
        </>
      )}
    >
      {() => (
        <For each={TASK_STATUS_ORDER}>
          {(status) => (
            <MenuItem
              kind="radio"
              checked={status === props.task.status}
              disabled={
                props.disabled ||
                (status === "canceled" && !!props.cancelBlocked)
              }
              title={status === "canceled" ? props.cancelBlocked : undefined}
              class="min-h-7 py-0 text-xs"
              onSelect={() => props.onPick(status)}
            >
              <StatusIcon status={status} />
              <span>
                {status === "canceled" && props.cancelBlocked
                  ? `${statusLabel(status)} (${props.cancelBlocked})`
                  : statusLabel(status)}
              </span>
            </MenuItem>
          )}
        </For>
      )}
    </DropdownMenu>
  );
}
