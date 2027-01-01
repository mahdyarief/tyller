import type { GitChangedFile_Serialize } from "@/core/commands";
import { ScmTooltip } from "@/features/source-control/ScmTooltip";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { FileIcon } from "@/ui/file-icon";
import { Icon } from "@/ui/icon";
import type { MenuAnchor } from "@/ui/menu-popup";
import {
  MoreHorizontalIcon,
  RemoveSquareIcon,
} from "@hugeicons/core-free-icons";
import { Show } from "solid-js";

export type ChangedFile = GitChangedFile_Serialize;

/** The native input around a small box gets 44 px on touch. */
export const TOUCH_CHECK =
  "pointer-coarse:[&>input]:-inset-4 pointer-coarse:[&>input]:size-[calc(100%+2rem)]";

export const accent: Record<string, string> = {
  A: "bg-emerald-500/85",
  "?": "bg-emerald-500/85",
  M: "bg-amber-500/85",
  D: "bg-rose-500/85",
  R: "bg-sky-500/85",
  U: "bg-rose-500/85",
};

export function fileName(path: string, windows: boolean) {
  return (
    path
      .split(windows ? /[\\/]/ : "/")
      .filter(Boolean)
      .at(-1) ?? path
  );
}

export function stageState(file: ChangedFile) {
  return file.staged && (file.unstaged || file.untracked)
    ? "indeterminate"
    : file.staged;
}

export function hasWorktreeChanges(file: ChangedFile) {
  return file.unstaged || file.untracked;
}

export function ChangedFileRow(props: {
  id: string;
  file: ChangedFile;
  openMenuId?: string;
  windows: boolean;
  focused: boolean;
  selected: boolean;
  busy: boolean;
  coarse: boolean;
  onOpen(): void;
  onStage(): void;
  onDiscard(): void;
  onMenu(anchor: MenuAnchor): void;
}) {
  const file = () => props.file;
  const name = () => fileName(file().path, props.windows);
  const pathLabel = () =>
    file().originalPath
      ? `${file().originalPath} → ${file().path}`
      : file().path.slice(0, -(name().length + 1));
  const code = () => {
    if (file().untracked) return "?";
    return hasWorktreeChanges(file())
      ? file().worktreeStatus
      : file().indexStatus;
  };
  const state = () => {
    if (file().untracked) return "Untracked";
    if (stageState(file()) === "indeterminate") return "Partially staged";
    return file().staged ? "Staged" : "Unstaged";
  };

  return (
    // biome-ignore lint/a11y/useFocusableInteractive: The listbox manages virtual row focus with aria-activedescendant.
    <div
      id={props.id}
      role="option"
      tabindex={-1}
      aria-selected={props.selected ? "true" : "false"}
      title={`${file().path} — ${state()}, ${file().statusLabel}`}
      class={[
        "group hit-dense [--hit-height:100%] relative flex h-full items-center gap-1 rounded-md px-2 hover:bg-accent/30",
        (props.focused || props.selected) && "bg-accent/60",
      ]}
      onContextMenu={(event) => {
        event.preventDefault();
        const bounds = event.currentTarget.getBoundingClientRect();
        const usePointer = event.clientX !== 0 || event.clientY !== 0;
        props.onMenu({
          trigger: event.currentTarget,
          x: usePointer ? event.clientX : bounds.left,
          y: usePointer ? event.clientY : bounds.bottom,
        });
      }}
    >
      <span
        aria-hidden="true"
        class={[
          "pointer-events-none absolute inset-y-1 left-0 w-0.5 rounded-full opacity-60 group-hover:opacity-100",
          accent[code()] ?? "bg-muted-foreground/40",
        ]}
      />
      <button
        type="button"
        aria-label={`Open diff for ${file().path}`}
        onClick={props.onOpen}
        class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 self-stretch text-left"
      >
        <FileIcon name={name()} class="size-4 shrink-0" />
        <span class="flex min-w-0 items-baseline gap-1.5">
          <span class="truncate text-xs font-medium">{name()}</span>
          <Show when={pathLabel()}>
            {(path) => (
              <span class="min-w-0 shrink-[99] truncate text-[11px] text-muted-foreground">
                {path()}
              </span>
            )}
          </Show>
        </span>
      </button>
      {/* Hidden, they take no room from the name. */}
      <div class="flex w-0 shrink-0 items-center opacity-0 group-hover:w-auto group-hover:opacity-100 group-focus-within:w-auto group-focus-within:opacity-100 has-aria-expanded:w-auto pointer-coarse:w-auto pointer-coarse:opacity-100">
        <Button
          type="button"
          size="icon-xs"
          variant="ghost"
          aria-label={`Actions for ${file().path}`}
          aria-haspopup="menu"
          aria-expanded={props.openMenuId ? "true" : "false"}
          aria-controls={props.openMenuId}
          class="pointer-coarse:hit-slot"
          onClick={(event) => props.onMenu({ trigger: event.currentTarget })}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              props.onMenu({
                trigger: event.currentTarget,
                initialFocus: "first",
              });
              return;
            }
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            props.onMenu({
              trigger: event.currentTarget,
              initialFocus: event.key === "ArrowUp" ? "last" : "first",
            });
          }}
        >
          <Icon icon={MoreHorizontalIcon} size={12} />
        </Button>
        {/* On touch, Discard is in the menu only. */}
        <Show when={!props.coarse && hasWorktreeChanges(file())}>
          <ScmTooltip
            label={`Discard ${file().path}`}
            side="top"
            type="button"
            size="icon-xs"
            variant="ghost"
            aria-label={`Discard ${file().path}`}
            disabled={props.busy}
            onClick={props.onDiscard}
          >
            <Icon icon={RemoveSquareIcon} size={11} />
          </ScmTooltip>
        </Show>
      </div>
      <Checkbox
        checked={stageState(file())}
        class={`ml-2 size-3.5 pointer-coarse:ml-3 ${TOUCH_CHECK}`}
        aria-label={`${stageState(file()) === true ? "Unstage" : "Stage"} ${file().path}`}
        disabled={props.busy}
        onCheckedChange={props.onStage}
      />
    </div>
  );
}
