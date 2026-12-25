import type { AgentEntity_Serialize, Tab_Serialize } from "@/core/commands";
import {
  type ActiveResumeRow,
  flattenGroups,
  historyKey,
  type ResumeHistoryEntry,
  type ResumeRow,
  resumableAgentName,
  resumeGroups,
  savedSessions,
} from "@/features/palette/lib/resumeSearch";
import {
  type DetachedShell,
  detachedShellKey,
  hostDetached,
  hostReattachDetached,
} from "@/features/terminal/lib/host";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import type { RemoteTab } from "@/web/tabs";
import { AlertCircleIcon, SearchIcon } from "@hugeicons/core-free-icons";
import {
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  Show,
} from "solid-js";

type Props = {
  spaceId: string;
  tabs: readonly Tab_Serialize[];
  entities?: Record<string, AgentEntity_Serialize>;
  remoteTabs?: readonly RemoteTab[];
  showHistory?: boolean;
  history?: readonly ResumeHistoryEntry[];
  historyLoading?: boolean;
  historyError?: string | null;
  onOpenActive: (tabId: number, leafId?: number) => void;
  onResumeHistory?: (entry: {
    agent: string;
    sessionId: string;
  }) => void | Promise<void>;
  onReattached?: (ptyId: number) => void;
  onDismiss: () => void;
};

type GroupModel = {
  key: string;
  heading: string;
  status?: string;
  rows: ResumeRow[];
};

export default function ResumePalette(props: Props) {
  const listId = createUniqueId();
  const inputId = createUniqueId();
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal<string>();
  const [detached, setDetached] = createSignal<DetachedShell[]>([]);
  const [reattached, setReattached] = createSignal<ReadonlySet<string>>(
    new Set(),
  );
  const [detachedLoading, setDetachedLoading] = createSignal(true);
  const [detachedError, setDetachedError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [actionError, setActionError] = createSignal<string | null>(null);
  // Synchronous lock: two clicks can arrive before the signal flushes.
  let inFlight: string | null = null;
  let input: HTMLInputElement | undefined;

  let mounted = true;
  hostDetached()
    .then((shells) => {
      if (mounted) setDetached(shells);
    })
    .catch((error: unknown) => {
      if (mounted) setDetachedError(errorMessage(error));
    })
    .finally(() => {
      if (mounted) setDetachedLoading(false);
    });
  onCleanup(() => {
    mounted = false;
  });

  const groups = createMemo<GroupModel[]>(() => {
    const next = resumeGroups(query(), {
      spaceId: props.spaceId,
      tabs: props.tabs,
      entities: props.entities,
      remoteTabs: props.remoteTabs,
      detached: detached(),
      history:
        props.history ?? (props.showHistory ? savedSessions(props.tabs) : []),
      reattached: reattached(),
    });
    const activeRows: ResumeRow[] = next.active.map((row) => ({
      kind: "active",
      key: row.key,
      row,
    }));
    const detachedRows: ResumeRow[] = next.detached.map((shell) => ({
      kind: "detached",
      key: `detached:${detachedShellKey(shell)}`,
      shell,
    }));
    const historyRows: ResumeRow[] = next.history.map((entry) => ({
      kind: "history",
      key: `history:${historyKey(entry)}`,
      entry,
    }));
    const search = query().trim();
    const detachedStatus = detachedLoading()
      ? "Loading detached shells…"
      : detachedError()
        ? `Couldn't read detached shells: ${detachedError()}`
        : detachedRows.length
          ? undefined
          : search
            ? "No matching detached shells"
            : "No detached shells";
    const historyStatus = props.historyLoading
      ? "Loading history…"
      : props.historyError
        ? `Couldn't read history: ${props.historyError}`
        : historyRows.length
          ? undefined
          : search
            ? "No matching history"
            : "No resumable history";
    return [
      {
        key: "active",
        heading: "Active",
        rows: activeRows,
        status: activeRows.length
          ? undefined
          : search
            ? "No matching active sessions"
            : "No active sessions",
      },
      {
        key: "detached",
        heading: "Detached",
        rows: detachedRows,
        status: detachedStatus,
      },
      {
        key: "history",
        heading: "History",
        rows: historyRows,
        status: historyStatus,
      },
    ];
  });

  const flat = createMemo(() =>
    flattenGroups({
      active: groups()
        .find((group) => group.key === "active")
        ?.rows.flatMap((row) =>
          row.kind === "active" ? [row.row] : [],
        ) as ActiveResumeRow[],
      detached: groups()
        .find((group) => group.key === "detached")
        ?.rows.flatMap((row) =>
          row.kind === "detached" ? [row.shell] : [],
        ) as DetachedShell[],
      history: groups()
        .find((group) => group.key === "history")
        ?.rows.flatMap((row) =>
          row.kind === "history" ? [row.entry] : [],
        ) as ResumeHistoryEntry[],
    }),
  );

  const activeKey = createMemo(() => selected() ?? flat()[0]?.key);

  const optionId = (key: string) =>
    `${listId}-${key.replace(/[^A-Za-z0-9_-]/g, "_")}`;

  function closeThen(fn: () => void) {
    props.onDismiss();
    setTimeout(fn, 0);
  }

  function activate(row: ResumeRow) {
    if (inFlight) return;
    setActionError(null);
    if (row.kind === "active") {
      closeThen(() => props.onOpenActive(row.row.tabId, row.row.leafId));
    } else if (row.kind === "detached") {
      void reattach(row.shell);
    } else {
      void resumeHistory(row.entry);
    }
  }

  async function reattach(shell: DetachedShell) {
    const key = detachedShellKey(shell);
    if (inFlight || reattached().has(key)) return;
    inFlight = `detached:${key}`;
    setBusy(inFlight);
    try {
      const ptyId = await hostReattachDetached(shell, props.spaceId);
      setReattached((previous) => new Set(previous).add(key));
      props.onReattached?.(ptyId);
      props.onDismiss();
    } catch (error) {
      inFlight = null;
      setBusy(null);
      setActionError(errorMessage(error));
    }
  }

  async function resumeHistory(entry: ResumeHistoryEntry) {
    if (inFlight) return;
    inFlight = `history:${historyKey(entry)}`;
    setBusy(inFlight);
    try {
      if (!props.onResumeHistory) {
        const saved =
          props.showHistory &&
          savedSessions(props.tabs).find(
            (item) => historyKey(item) === historyKey(entry),
          );
        if (!saved) throw new Error("Session no longer available");
        props.onOpenActive(saved.tabId, saved.leafId);
      } else
        await props.onResumeHistory({
          agent: entry.agent,
          sessionId: entry.sessionId,
        });
      props.onDismiss();
    } catch (error) {
      inFlight = null;
      setBusy(null);
      setActionError(errorMessage(error));
    }
  }

  function keyDown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) return;
    const rows = flat();
    if (rows.length === 0) return;
    const current = Math.max(
      0,
      rows.findIndex((row) => row.key === activeKey()),
    );
    let next = current;
    if (event.key === "ArrowDown") next = (current + 1) % rows.length;
    else if (event.key === "ArrowUp")
      next = (current - 1 + rows.length) % rows.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = rows.length - 1;
    else if (event.key === "Enter") {
      event.preventDefault();
      activate(rows[current]);
      return;
    } else return;
    event.preventDefault();
    setSelected(rows[next].key);
    document
      .getElementById(optionId(rows[next].key))
      ?.scrollIntoView?.({ block: "nearest" });
  }

  return (
    <Dialog
      title="Resume Sessions"
      hideHeader
      showCloseButton={false}
      description="Search live sessions, detached shells, and resumable provider history."
      shortcutScope="command-palette"
      initialFocus={() => input}
      onDismiss={props.onDismiss}
      onEscapeKeyDown={(event) => {
        if (event.isComposing || event.keyCode === 229) event.preventDefault();
      }}
      onKeyDown={keyDown}
      class="w-[min(680px,calc(100vw-32px))] overflow-hidden p-0"
    >
      <div class="flex flex-col overflow-hidden rounded-lg p-1">
        <div class="p-1 pb-0">
          <div class="relative flex h-7 w-full items-center rounded-md border border-transparent bg-input/50 pl-3">
            <Icon
              icon={SearchIcon}
              size={16}
              strokeWidth={2}
              class="shrink-0 opacity-50"
            />
            <input
              ref={input}
              id={inputId}
              type="text"
              role="combobox"
              aria-label="Search sessions to resume"
              aria-autocomplete="list"
              aria-expanded="true"
              aria-controls={listId}
              aria-activedescendant={
                activeKey() ? optionId(activeKey() ?? "") : undefined
              }
              value={query()}
              placeholder="Search active sessions, detached shells, or history…"
              onInput={(event) => {
                setQuery(event.currentTarget.value);
                setSelected(undefined);
              }}
              class="w-full text-xs outline-hidden"
            />
          </div>
        </div>
        <Show when={actionError()}>
          <div
            role="alert"
            class="mx-2 mt-2 flex items-center gap-2 rounded-md bg-destructive/10 px-3 py-2 text-[12.5px] text-destructive"
          >
            <Icon icon={AlertCircleIcon} size={16} strokeWidth={1.75} />
            {actionError()}
          </div>
        </Show>
        <div
          id={listId}
          role="listbox"
          data-slot="scroll-area-viewport"
          aria-label="Resume results"
          class="scroll-py-1 max-h-[420px] overflow-x-hidden overflow-y-auto pr-3"
        >
          <For each={groups()} keyed={(group) => group.key}>
            {(group) => (
              // biome-ignore lint/a11y/useSemanticElements: A listbox group organizes options without introducing form controls.
              <div
                role="group"
                aria-label={group().heading}
                class="overflow-hidden p-1.5 text-foreground"
              >
                <div
                  aria-hidden="true"
                  class="px-3 py-2 text-xs font-medium text-muted-foreground"
                >
                  {group().heading}
                </div>
                <Show when={group().status}>
                  <div
                    role="status"
                    class="flex items-center gap-2 px-3 py-2 text-[12.5px] text-muted-foreground"
                  >
                    {group().status}
                  </div>
                </Show>
                <For each={group().rows} keyed={(row) => row.key}>
                  {(row) => (
                    <button
                      type="button"
                      tabindex={-1}
                      id={optionId(row().key)}
                      role="option"
                      aria-selected={
                        activeKey() === row().key ? "true" : "false"
                      }
                      aria-disabled={busy() ? "true" : undefined}
                      disabled={busy() !== null && busy() === row().key}
                      onMouseDown={(event) => event.preventDefault()}
                      onPointerMove={() => {
                        if (!inFlight) setSelected(row().key);
                      }}
                      onClick={() => activate(row())}
                      class="group/resume-item relative flex w-full cursor-default items-center h-7 gap-2 rounded-md px-2.5 text-left text-xs pointer-coarse:h-8 font-medium outline-hidden select-none aria-selected:bg-muted aria-selected:text-foreground disabled:pointer-events-none disabled:opacity-50"
                    >
                      <RowContent row={row} />
                    </button>
                  )}
                </For>
              </div>
            )}
          </For>
        </div>
      </div>
    </Dialog>
  );
}

function RowContent(props: { row: () => ResumeRow }) {
  const view = createMemo(() => {
    const row = props.row();
    if (row.kind === "active")
      return {
        kind: "Active",
        title: `${row.row.name} · ${row.row.title}`,
        detail: row.row.status.replaceAll("-", " "),
      };
    if (row.kind === "detached")
      return {
        kind: "Detached",
        title: row.shell.title || row.shell.cwd || `Shell ${row.shell.id}`,
        detail: `${row.shell.agent ? `${row.shell.agent} · ` : ""}${row.shell.cwd ?? ""}`,
      };
    return {
      kind: "History",
      title: row.entry.title || row.entry.sessionId,
      detail: `${resumableAgentName(row.entry.agent)} · ${row.entry.sessionId}`,
    };
  });
  return (
    <>
      <KindBadge kind={view().kind} />
      <span class="min-w-0 flex-1 truncate">{view().title}</span>
      <span class="ml-auto max-w-56 shrink-0 truncate text-[11px] font-normal text-muted-foreground">
        {view().detail}
      </span>
    </>
  );
}

function KindBadge(props: { kind: string }) {
  return (
    <span class="w-16 shrink-0 rounded-md bg-muted px-2 py-0.5 text-center text-[10.5px] font-medium text-muted-foreground group-aria-selected/resume-item:bg-background">
      {props.kind}
    </span>
  );
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  return "unexpected error";
}
