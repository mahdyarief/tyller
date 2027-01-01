import { displayAgent } from "@/features/agents/lib/format";
import { createSignal, For, Show } from "solid-js";
import {
  attentionCount,
  type Group,
  groupAccent,
  needsCloseConfirm,
  readStorage,
  saveCollapsed,
  shortCwd,
  spaceInitial,
  tabKey,
} from "./monitorTabs";
import { panes, type RemotePane, type RemoteTab } from "./tabs";

const STATE_LABEL: Record<string, string> = {
  working: "running",
  attention: "waiting",
  finished: "done",
  idle: "idle",
  quiet: "quiet",
};

const STATE_COLOR: Record<string, string> = {
  working: "bg-emerald-500",
  attention: "bg-amber-500",
  finished: "bg-sky-500",
  idle: "bg-muted-foreground",
};

function AgentChip(props: { tab: RemoteTab }) {
  const state = () => props.tab.agent?.state;
  const kind = () => props.tab.agent?.kind ?? "agent";
  return (
    <Show when={state()}>
      {(s) => (
        <span class="flex shrink-0 items-center gap-1 text-[10px] text-muted-foreground">
          <svg viewBox="0 0 16 16" aria-hidden="true" class="size-3">
            <path d="M8 1l1.7 4.3L14 7l-4.3 1.7L8 13 6.3 8.7 2 7l4.3-1.7z" fill="currentColor" opacity="0.7" />
          </svg>
          <span class={`size-1.5 rounded-full ${STATE_COLOR[s()] ?? STATE_COLOR.idle}`} />
          {kind().startsWith("custom-") ? displayAgent(kind()) : kind()}{" "}
          {props.tab.agent?.silent && s() === "idle"
            ? "running"
            : (STATE_LABEL[s()] ?? "")}
        </span>
      )}
    </Show>
  );
}

function TabDetailsText(props: { tab: RemoteTab }): string {
  const cwd = shortCwd(props.tab.cwd);
  const count = panes(props.tab).length;
  return [cwd, count > 1 ? `${count} panes` : null, props.tab.mode === "blocks" ? "blocks" : null]
    .filter(Boolean)
    .join(" · ");
}

function TabButton(props: {
  tab: RemoteTab;
  active: boolean;
  onSelect: () => void;
  onClose: (() => void) | null;
}) {
  const [confirming, setConfirming] = createSignal(false);
  const details = () => TabDetailsText(props);
  return (
    <div class={`flex w-full items-stretch gap-2 rounded pr-1 text-xs ${props.active ? "bg-accent text-accent-foreground" : "hover:bg-accent/50"}`}>
      <button
        type="button"
        onClick={() => { setConfirming(false); props.onSelect(); }}
        class="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left"
      >
        <span class="flex min-w-0 flex-1 flex-col">
          <span class="truncate">{props.tab.title}</span>
          <Show when={details()}>
            <span class="truncate text-[10px] text-muted-foreground" title={props.tab.cwd}>{details()}</span>
          </Show>
        </span>
        <AgentChip tab={props.tab} />
      </button>
      <Show when={props.onClose}>
        <Show
          when={confirming()}
          fallback={
            <button
              type="button"
              onClick={() => {
                if (needsCloseConfirm(props.tab)) setConfirming(true);
                else props.onClose?.();
              }}
              aria-label={`Close ${props.tab.title}`}
              data-remote-touch-target=""
              class="min-h-6 min-w-6 rounded-md px-1.5 text-muted-foreground hover:bg-background hover:text-foreground"
            >
              ×
            </button>
          }
        >
          <span class="flex shrink-0 items-center gap-0.5 text-[10px]">
            <span class="text-muted-foreground">Close?</span>
            <button
              type="button"
              onClick={() => { props.onClose?.(); setConfirming(false); }}
              aria-label={`Close ${props.tab.title}`}
              data-remote-touch-target=""
              class="min-h-6 min-w-6 rounded-md px-1.5 font-medium text-destructive hover:bg-background"
            >
              Close
            </button>
            <button
              type="button"
              onClick={() => setConfirming(false)}
              data-remote-touch-target=""
              class="min-h-6 min-w-6 rounded-md px-1.5 text-muted-foreground hover:bg-background hover:text-foreground"
            >
              Cancel
            </button>
          </span>
        </Show>
      </Show>
    </div>
  );
}

export function TabList(props: {
  groups: Group[];
  currentKey: string | null;
  onSelect: (tab: RemoteTab) => void;
  onClose: ((tab: RemoteTab) => void) | null;
  onNew: ((group: Group) => void) | null;
}) {
  const initial = readStorage();
  const [collapsed, setCollapsed] = createSignal<Set<string>>(initial.collapsed);
  const toggle = (key: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      saveCollapsed(next);
      return next;
    });
  return (
    <div class="flex flex-col gap-3 p-2">
      <For each={props.groups}>
        {(group) => {
          const accent = () => groupAccent(group);
          const open = () => !collapsed().has(group.key);
          return (
            <section>
              <div class="flex items-start gap-1 px-1 pb-1">
                <button
                  type="button"
                  onClick={() => toggle(group.key)}
                  aria-expanded={open() ? "true" : "false"}
                  class="flex min-w-0 flex-1 items-start gap-1.5 rounded-md px-1 py-0.5 text-left hover:bg-accent"
                >
                  <span aria-hidden="true" class={`mt-1 w-2 shrink-0 text-[9px] text-muted-foreground transition-transform ${open() ? "rotate-90" : ""}`}>▶</span>
                  <span
                    aria-hidden="true"
                    class="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-[5px] text-[10px] font-semibold"
                    style={{ color: accent(), "background-color": `color-mix(in oklch, ${accent()} 16%, transparent)`, "box-shadow": `inset 0 0 0 1px color-mix(in oklch, ${accent()} 35%, transparent)` }}
                  >
                    {spaceInitial(group.label)}
                  </span>
                  <span class="min-w-0 flex-1">
                    <span class="flex items-center gap-1 text-xs font-semibold">
                      <Show when={attentionCount(group.tabs) > 0}>
                        <span aria-hidden="true" class="tyller-attention-pulse size-1.5 shrink-0 rounded-full bg-amber-500" />
                      </Show>
                      <span class="truncate">{group.label}</span>
                    </span>
                    <span class="block truncate text-[10px] text-muted-foreground">
                      {[group.label === group.workspace ? null : group.workspace, group.host === "browser" ? "in a browser" : "on the desktop", `${group.tabs.length} ${group.tabs.length === 1 ? "tab" : "tabs"}`].filter(Boolean).join(" · ")}
                    </span>
                  </span>
                </button>
                <Show when={props.onNew}>
                  <button
                    type="button"
                    onClick={() => props.onNew?.(group)}
                    aria-label={`New terminal in ${group.label}`}
                    class="size-6 shrink-0 rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
                  >
                    +
                  </button>
                </Show>
              </div>
              <Show when={open()}>
                <ul class="ml-3 flex flex-col gap-0.5 border-l-2 pl-1" style={{ "border-color": `color-mix(in oklch, ${accent()} 45%, transparent)` }}>
                  <For each={group.tabs}>
                    {(tab) => (
                      <li>
                        <TabButton tab={tab} active={tabKey(tab) === props.currentKey} onSelect={() => props.onSelect(tab)} onClose={props.onClose ? () => props.onClose?.(tab) : null} />
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </section>
          );
        }}
      </For>
    </div>
  );
}

export function PanePicker(props: {
  list: RemotePane[];
  selected: number | null;
  onSelect: (pane: RemotePane) => void;
}) {
  return (
    <Show when={props.list.length >= 2}>
      <div class="absolute inset-x-0 top-0 z-10 flex justify-center gap-1 p-1">
        <For each={props.list}>
          {(pane, index) => (
            <button
              type="button"
              onClick={() => props.onSelect(pane)}
              class={`rounded-md px-2 py-0.5 text-[10px] ${pane.leafId === props.selected ? "bg-primary text-primary-foreground" : "bg-black/60 text-white"}`}
            >
              pane {index() + 1}
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}
