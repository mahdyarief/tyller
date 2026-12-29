import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import type { TabsSnapshotController } from "@/web/tabs";
import { activePane } from "@/web/tabs";
import { RemoteTerminal } from "@/web/terminal/RemoteTerminal";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { emitTo } from "@tauri-apps/api/event";
import { createMemo, createSignal, For, Show } from "solid-js";

export type DesktopTabEntry = {
  windowLabel: string;
  tab: import("@/web/tabs").RemoteTab;
};

export function otherWindowTabs(
  snapshot: import("@/web/tabs").TabSnapshot | null,
  myLabel: string,
): DesktopTabEntry[] {
  if (!snapshot) return [];
  return snapshot.tabs
    .filter((tab) => tab.window !== myLabel)
    .map((tab) => ({ windowLabel: tab.window, tab }));
}

export function DesktopTabsPanel(props: {
  activeSpaceId: string;
  myLabel: string;
  localTerminalTabs: ReadonlyArray<{
    id: number;
    title: string;
    spaceId?: string;
  }>;
  tabsSnapshot?: TabsSnapshotController;
}) {
  const [selected, setSelected] = createSignal<DesktopTabEntry | null>(null);
  const [canInput, setCanInput] = createSignal(false);

  void fetch("/api/me")
    .then((r) => (r.ok ? r.json() : null))
    .then((me: { grant?: { input?: boolean } } | null) => {
      setCanInput(Boolean(me?.grant?.input));
    })
    .catch(() => {});

  function takeOver(entry: DesktopTabEntry) {
    void emitTo(entry.windowLabel, "remote:take-over-tab", {
      tabId: entry.tab.id,
      targetWindow: props.myLabel,
      spaceId: props.activeSpaceId,
    });
    setSelected(null);
  }

  const snapshot = () => props.tabsSnapshot?.snapshot() ?? null;
  const entries = createMemo(() => otherWindowTabs(snapshot(), props.myLabel));

  const selectedPane = () => {
    const s = selected();
    return s ? activePane(s.tab) : undefined;
  };
  const selectedPtyId = () => selectedPane()?.ptyId ?? null;

  return (
    <div class="flex h-full min-h-0 flex-col gap-2 p-2 text-xs">
      <div class="flex items-center justify-between px-1 text-[11px] font-medium text-muted-foreground">
        <span>Desktop windows</span>
        <span>{entries().length}</span>
      </div>

      <Show
        when={selected() && selectedPtyId() != null}
        fallback={
          <div class="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto">
            <Show
              when={entries().length}
              fallback={
                <p class="px-1 py-2 text-[11px] text-muted-foreground">
                  No tabs open on other windows.
                </p>
              }
            >
              <For each={entries()}>
                {(entry) => {
                  const pane = activePane(entry.tab);
                  const hasPty = pane?.ptyId != null;
                  return (
                    <div class="flex items-center justify-between gap-2 rounded px-2 py-1.5 hover:bg-muted/50">
                      <button
                        type="button"
                        class="min-w-0 flex-1 text-left"
                        onClick={() => {
                          if (hasPty) setSelected(entry);
                        }}
                      >
                        <div class="truncate font-medium">
                          {entry.tab.title}
                        </div>
                        <div class="truncate text-[10px] text-muted-foreground">
                          {entry.windowLabel}
                          {entry.tab.workspace?.label
                            ? ` · ${entry.tab.workspace.label}`
                            : ""}
                        </div>
                      </button>
                      <Show when={hasPty}>
                        <Button
                          size="xs"
                          variant="outline"
                          onClick={() => takeOver(entry)}
                        >
                          Take over
                        </Button>
                      </Show>
                    </div>
                  );
                }}
              </For>
            </Show>

            <Show when={props.localTerminalTabs.length > 0}>
              <div class="mt-3 border-t border-border/50 pt-2">
                <div class="mb-1 px-1 text-[11px] font-medium text-muted-foreground">
                  Browser terminals
                </div>
                <For each={props.localTerminalTabs}>
                  {(t) => (
                    <div class="flex items-center justify-between gap-2 rounded px-2 py-1">
                      <span class="truncate">{t.title}</span>
                      <Button
                        size="xs"
                        variant="ghost"
                        onClick={() =>
                          void emitTo("main", "remote:take-over-tab", {
                            tabId: t.id,
                            targetWindow: "main",
                            spaceId: t.spaceId ?? props.activeSpaceId,
                            fromWindow: props.myLabel,
                          })
                        }
                      >
                        Send back
                      </Button>
                    </div>
                  )}
                </For>
              </div>
            </Show>
          </div>
        }
      >
        <div class="flex min-h-0 flex-1 flex-col gap-1.5 rounded border border-border/60 bg-card/40 p-1.5">
          <div class="flex items-center justify-between gap-2">
            <span class="truncate font-medium">
              {selected()!.tab.title} ({selected()!.windowLabel})
            </span>
            <div class="flex items-center gap-1">
              <Button
                size="xs"
                variant="outline"
                onClick={() => takeOver(selected()!)}
              >
                Take over
              </Button>
              <IconButton label="Close" icon={Cancel01Icon} size="icon-xs" onClick={() => setSelected(null)} />
            </div>
          </div>
          <div class="min-h-0 flex-1 overflow-hidden rounded border border-border/40">
            <Show when={selectedPtyId() != null}>
              <RemoteTerminal ptyId={selectedPtyId()!} typing={canInput()} />
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}
