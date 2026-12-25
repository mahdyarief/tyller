import { useCoarsePointer } from "@/core/useNarrowViewport";
import { cn } from "@/core/utils";
import { isRemoteRuntime } from "@/lib/remoteRuntime";
import { Icon } from "@/ui/Icon";
import {
  ComputerTerminal01Icon,
  CpuIcon,
  DashboardSpeed01Icon,
  Folder01Icon,
  HardDriveIcon,
  ServerStack01Icon,
} from "@hugeicons/core-free-icons";
import { Portal } from "@solidjs/web";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import {
  diskFor,
  type FolderSize,
  formatDisk,
  formatFolderSize,
  formatResourceUsage,
  type ResourceUsage,
  type UsageLevel,
} from "./lib/resourceUsage";

const BAR: Record<UsageLevel, string> = {
  calm: "bg-emerald-500",
  warm: "bg-amber-500",
  busy: "bg-red-500",
};

const BUSY_TEXT = "text-amber-600 dark:text-amber-400";

function Meter(props: {
  icon: typeof CpuIcon;
  title: string;
  value: string;
  detail: string;
  percent: number;
  level: UsageLevel;
}) {
  return (
    <div class="flex flex-col gap-1.5">
      <div class="flex items-center gap-2">
        <Icon
          icon={props.icon}
          size={13}
          strokeWidth={1.8}
          class="text-muted-foreground"
        />
        <span class="font-medium">{props.title}</span>
        <span class="ml-auto font-semibold tabular-nums">{props.value}</span>
      </div>
      <div
        aria-hidden="true"
        class="h-1.5 overflow-hidden rounded-full bg-muted"
      >
        <div
          class={cn(
            "h-full rounded-full transition-[width] duration-500",
            BAR[props.level],
          )}
          style={{ width: `${props.percent}%` }}
        />
      </div>
      <span class="text-[10px] text-muted-foreground tabular-nums">
        {props.detail}
      </span>
    </div>
  );
}

function Stat(props: { label: string; value: string; hint: string }) {
  return (
    <div class="flex flex-col gap-0.5 rounded-md bg-muted/60 px-2.5 py-2">
      <span class="text-[10px] uppercase tracking-wide text-muted-foreground">
        {props.label}
      </span>
      <span class="text-[13px] font-semibold tabular-nums">{props.value}</span>
      <span class="text-[10px] text-muted-foreground">{props.hint}</span>
    </div>
  );
}

/** What the card knows about the explorer's folder's size. */
export type FolderSizeState =
  | { status: "counting" }
  | { status: "done"; size: FolderSize }
  | { status: "failed" };

function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

function DiskRow(props: {
  mount: string;
  percent: number;
  level: UsageLevel;
  detail: string;
}) {
  return (
    <div class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1">
      <span class="truncate font-mono text-[10px]" title={props.mount}>
        {props.mount}
      </span>
      <span class="text-[10px] text-muted-foreground tabular-nums">
        {props.detail}
      </span>
      <div
        aria-hidden="true"
        class="col-span-2 h-1 overflow-hidden rounded-full bg-muted"
      >
        <div
          class={cn("h-full rounded-full", BAR[props.level])}
          style={{ width: `${props.percent}%` }}
        />
      </div>
    </div>
  );
}

export function StorageSection(props: {
  usage: ResourceUsage;
  folder: string | null;
  folderSize: FolderSizeState | null;
  folderNote: string | null;
}) {
  const folderDisk = createMemo(() => diskFor(props.folder, props.usage.disks));
  const folderDiskShown = createMemo(() => {
    const d = folderDisk();
    return d ? formatDisk(d) : null;
  });
  const folderShown = createMemo(() => {
    const s = props.folderSize;
    return s?.status === "done" ? formatFolderSize(s.size) : null;
  });
  return (
    <>
      <Show when={folderDisk()}>
        {(d) => (
          <Show when={folderDiskShown()}>
            {(ds) => (
              <Meter
                icon={HardDriveIcon}
                title={`Disk ${d().mountPoint}`}
                value={`${ds().percent}%`}
                detail={`${ds().used} of ${ds().total} in use`}
                percent={ds().percent}
                level={ds().level}
              />
            )}
          </Show>
        )}
      </Show>
      <Show
        when={props.folder}
        fallback={
          <Show when={props.folderNote}>
            {(note) => (
              <span class="text-[10px] text-muted-foreground">{note()}</span>
            )}
          </Show>
        }
      >
        {(folder) => (
          <div class="flex items-start gap-2 rounded-md bg-muted/60 px-2.5 py-2">
            <Icon
              icon={Folder01Icon}
              size={13}
              strokeWidth={1.8}
              class="mt-0.5 shrink-0 text-muted-foreground"
            />
            <div class="flex min-w-0 flex-1 flex-col gap-0.5">
              <div class="flex items-center gap-2">
                <span class="truncate font-medium" title={folder()}>
                  {baseName(folder())}
                </span>
                <span class="ml-auto shrink-0 font-semibold tabular-nums">
                  {folderShown()?.size ??
                    (props.folderSize?.status === "failed" ? "—" : "Counting…")}
                </span>
              </div>
              <span class="text-[10px] text-muted-foreground">
                {folderShown()?.detail ??
                  (props.folderSize?.status === "failed"
                    ? "This folder can't be read"
                    : "The folder open in the explorer")}
              </span>
            </div>
          </div>
        )}
      </Show>
      <Show
        when={
          props.usage.disks.length > 1 ||
          (props.usage.disks.length === 1 && !folderDisk())
        }
      >
        <div class="flex flex-col gap-2">
          <span class="text-[10px] uppercase tracking-wide text-muted-foreground">
            All disks
          </span>
          <For each={props.usage.disks}>
            {(disk) => {
              const d = formatDisk(disk);
              return (
                <DiskRow
                  mount={disk.mountPoint}
                  percent={d.percent}
                  level={d.level}
                  detail={`${d.used} / ${d.total}`}
                />
              );
            }}
          </For>
        </div>
      </Show>
    </>
  );
}

/** The figures, without the polling, so a test can render them. */
export function ResourceUsageView(props: {
  usage: ResourceUsage;
  folder?: string | null;
  folderSize?: FolderSizeState | null;
  folderNote?: string | null;
  compact?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const shown = createMemo(() => formatResourceUsage(props.usage));
  const remote = isRemoteRuntime();
  const folderDisk = createMemo(() =>
    diskFor(props.folder ?? null, props.usage.disks),
  );
  const barDisk = createMemo(
    () => folderDisk() ?? props.usage.disks[0] ?? null,
  );
  const barShown = createMemo(() => {
    const d = barDisk();
    return d ? formatDisk(d) : null;
  });
  const coarse = useCoarsePointer();
  let suppressFocusOpen = false;
  let button: HTMLButtonElement | undefined;
  let content: HTMLDivElement | undefined;
  const [anchor, setAnchor] = createSignal({ top: 0, right: 8 });

  const place = () => {
    if (!button || typeof window === "undefined") return;
    const r = button.getBoundingClientRect();
    const w = Math.min(288, window.innerWidth - 16);
    const right = Math.max(
      8,
      Math.min(window.innerWidth - r.right, window.innerWidth - 8 - w),
    );
    setAnchor({ top: r.top - 8, right });
  };

  const setOpen = (next: boolean) => {
    if (next) place();
    props.onOpenChange?.(next);
  };

  let closeTimer: ReturnType<typeof setTimeout> | undefined;
  const cancelClose = () => {
    if (closeTimer) {
      clearTimeout(closeTimer);
      closeTimer = undefined;
    }
  };
  const scheduleClose = () => {
    cancelClose();
    closeTimer = setTimeout(() => {
      props.onOpenChange?.(false);
    }, 120);
  };

  createEffect(
    () => props.open,
    (open) => {
      if (!open || typeof window === "undefined") return;
      const onResize = () => place();
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          suppressFocusOpen = true;
          props.onOpenChange?.(false);
          button?.focus();
          setTimeout(() => {
            suppressFocusOpen = false;
          }, 0);
        }
      };
      window.addEventListener("resize", onResize);
      window.addEventListener("scroll", onResize, true);
      window.addEventListener("keydown", onKey);
      onCleanup(() => {
        window.removeEventListener("resize", onResize);
        window.removeEventListener("scroll", onResize, true);
        window.removeEventListener("keydown", onKey);
      });
    },
  );

  const onPointerDownOutside = (e: PointerEvent) => {
    const t = e.target;
    if (!(t instanceof Node)) return;
    if (button?.contains(t) || content?.contains(t)) return;
    props.onOpenChange?.(false);
  };
  createEffect(
    () => props.open,
    (open) => {
      if (!open || typeof document === "undefined") return;
      document.addEventListener("pointerdown", onPointerDownOutside);
      onCleanup(() =>
        document.removeEventListener("pointerdown", onPointerDownOutside),
      );
    },
  );

  return (
    <div class="relative shrink-0">
      <button
        ref={button}
        type="button"
        data-testid="resource-usage"
        aria-label="Host resources"
        aria-expanded={props.open ? "true" : "false"}
        aria-haspopup="dialog"
        class="flex shrink-0 cursor-default items-center gap-2 rounded-md tabular-nums text-muted-foreground"
        onMouseEnter={() => {
          cancelClose();
          if (!coarse()) setOpen(true);
        }}
        onMouseLeave={(e) => {
          if (coarse()) return;
          const next = e.relatedTarget;
          if (next instanceof Node && content?.contains(next)) {
            cancelClose();
            return;
          }
          scheduleClose();
        }}
        onFocus={() => {
          if (suppressFocusOpen) return;
          if (!coarse()) setOpen(true);
        }}
        onBlur={(e) => {
          if (coarse()) return;
          const next = e.relatedTarget;
          if (next instanceof Node && content?.contains(next)) return;
          props.onOpenChange?.(false);
        }}
        onClick={(e) => {
          if (!coarse()) return;
          e.preventDefault();
          setOpen(!props.open);
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            props.onOpenChange?.(false);
          }
        }}
      >
        <Icon icon={DashboardSpeed01Icon} size={12} strokeWidth={2} />
        <Show when={!props.compact}>
          <span class={shown().cpu.level === "busy" ? BUSY_TEXT : undefined}>
            {shown().cpu.label}
          </span>
          <span class={shown().memory.level === "busy" ? BUSY_TEXT : undefined}>
            {shown().memory.label}
          </span>
          <Show when={barShown()}>
            {(d) => (
              <span class={d().level === "busy" ? BUSY_TEXT : undefined}>
                {d().label}
              </span>
            )}
          </Show>
        </Show>
      </button>
      <Show when={props.open}>
        <Portal>
          <div
            ref={content}
            role="dialog"
            aria-label="Resource usage"
            class="fixed z-50 w-72 max-w-[calc(100vw-16px)] rounded-lg border border-border bg-popover p-0 text-xs text-popover-foreground shadow-lg"
            style={{
              top: `${anchor().top}px`,
              right: `${anchor().right}px`,
              transform: "translateY(-100%)",
            }}
            onMouseEnter={() => {
              cancelClose();
              if (!coarse()) props.onOpenChange?.(true);
            }}
            onMouseLeave={(e) => {
              if (coarse()) return;
              const next = e.relatedTarget;
              if (next instanceof Node && button?.contains(next)) {
                cancelClose();
                return;
              }
              scheduleClose();
            }}
          >
            <div class="flex items-center gap-2 border-b border-border px-3 py-2.5">
              <span class="flex size-6 items-center justify-center rounded-md bg-muted">
                <Icon icon={ServerStack01Icon} size={13} strokeWidth={1.8} />
              </span>
              <div class="flex min-w-0 flex-col">
                <span class="truncate text-[12px] font-semibold">
                  {shown().host ?? (remote ? "Host" : "This machine")}
                </span>
                <span class="text-[10px] text-muted-foreground">
                  {remote ? "The host Tyller runs on" : "Resource usage"}
                </span>
              </div>
              <span class="ml-auto flex items-center gap-1 text-[10px] text-muted-foreground">
                <span class="size-1.5 animate-pulse rounded-full bg-emerald-500" />
                Live
              </span>
            </div>
            <div class="flex flex-col gap-3 px-3 py-3 text-[11px]">
              <Meter
                icon={CpuIcon}
                title="CPU"
                value={`${shown().cpu.percent}%`}
                detail={`Across ${shown().cpu.cores}`}
                percent={shown().cpu.percent}
                level={shown().cpu.level}
              />
              <Meter
                icon={ComputerTerminal01Icon}
                title="Memory"
                value={`${shown().memory.percent}%`}
                detail={`${shown().memory.used} of ${shown().memory.total} in use`}
                percent={shown().memory.percent}
                level={shown().memory.level}
              />
              <div
                class={cn(
                  "grid gap-2",
                  shown().load ? "grid-cols-2" : "grid-cols-1",
                )}
              >
                <Stat
                  label="Tyller"
                  value={shown().tyller}
                  hint="App, shells, jobs"
                />
                <Show when={shown().load}>
                  {(load) => (
                    <Stat label="Load" value={load()} hint="1-minute average" />
                  )}
                </Show>
              </div>
              <StorageSection
                usage={props.usage}
                folder={props.folder ?? null}
                folderSize={props.folderSize ?? null}
                folderNote={props.folderNote ?? null}
              />
            </div>
          </div>
        </Portal>
      </Show>
    </div>
  );
}
