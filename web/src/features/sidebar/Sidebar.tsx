import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
  type ResizablePanelHandle,
} from "@/ui/resizable/resizable";
import type { JSX } from "@solidjs/web";
import { createSignal, onCleanup, Show } from "solid-js";

import { SidebarRail } from "./SidebarRail";
import { read, write } from "./storage";

export type SidebarView = "explorer" | "source-control" | "problems" | "desktop" | "agents" | "diagrams" | "mind-maps";
const VIEWS: readonly SidebarView[] = ["explorer", "source-control", "problems", "agents", "diagrams", "mind-maps", "desktop"];
type Explorer = { focus(): void; isFocused(): boolean };

const widthKey = "tyller.sidebar.width";
const viewKey = "tyller.sidebar.view";
const collapsedKey = "tyller.sidebar.collapsed";

function clampWidth(width: number) {
  return Math.min(480, Math.max(220, Math.round(width)));
}

export function createSidebar(
  explorer?: () => Explorer | undefined,
  agentsEnabled = () => false,
) {
  const storedWidth = Number.parseInt(read(widthKey) ?? "", 10);
  let width = Number.isFinite(storedWidth) ? clampWidth(storedWidth) : 260;
  const storedView = read(viewKey) as SidebarView | null;
  let currentView: SidebarView =
    storedView && VIEWS.includes(storedView) ? storedView : "explorer";
  let hidden = read(collapsedKey) === "1";
  const initialWidth = hidden ? 0 : width;
  const [chosen, setView] = createSignal(currentView);
  const view = (): SidebarView =>
    chosen() === "agents" && !agentsEnabled() ? "explorer" : chosen();
  const [collapsed, setCollapsed] = createSignal(hidden);
  let panel: ResizablePanelHandle | undefined;
  let focusFrame = 0;
  let widthTimer: ReturnType<typeof setTimeout> | undefined;
  let returnFocus: HTMLElement | null = null;

  function selectView(next: SidebarView) {
    if (next === currentView) return;
    currentView = next;
    setView(next);
    write(viewKey, next);
  }

  function openView(next: SidebarView) {
    selectView(next);
    if (hidden) panel?.resize(width);
  }

  onCleanup(() => {
    cancelAnimationFrame(focusFrame);
    if (widthTimer !== undefined) {
      clearTimeout(widthTimer);
      write(widthKey, String(width));
    }
  });

  return {
    view,
    agentsEnabled,
    collapsed,
    initialWidth,
    register(handle: ResizablePanelHandle) {
      panel = handle;
    },
    selectView,
    openView,
    toggle() {
      if (hidden) panel?.resize(width);
      else panel?.collapse();
    },
    cycleView(next: SidebarView) {
      if (!hidden && view() === next) panel?.collapse();
      else openView(next);
    },
    onResize(size: number) {
      const next = size <= 0;
      if (next === hidden) return;
      hidden = next;
      setCollapsed(next);
      write(collapsedKey, next ? "1" : "0");
    },
    persistWidth(isUserInteraction: boolean) {
      const next = panel?.getSize().inPixels ?? 0;
      if (!isUserInteraction || next <= 0) return;
      width = clampWidth(next);
      clearTimeout(widthTimer);
      widthTimer = setTimeout(() => {
        widthTimer = undefined;
        write(widthKey, String(width));
      }, 200);
    },
    toggleExplorerFocus() {
      if (
        !hidden &&
        view() === "explorer" &&
        explorer?.()?.isFocused()
      ) {
        if (returnFocus?.isConnected) returnFocus.focus();
        else if (document.activeElement instanceof HTMLElement)
          document.activeElement.blur();
        returnFocus = null;
        return;
      }
      const active = document.activeElement;
      returnFocus =
        active instanceof HTMLElement && active !== document.body
          ? active
          : null;
      openView("explorer");
      cancelAnimationFrame(focusFrame);
      focusFrame = requestAnimationFrame(() => explorer?.()?.focus());
    },
  };
}

export function Sidebar(props: {
  controller: ReturnType<typeof createSidebar>;
  changedCount?: number;
  problemCount?: number;
  /** A browser on `/app`: the Desktop panel joins the rail. */
  desktop?: boolean;
  renderView: (view: SidebarView) => JSX.Element;
  children: JSX.Element;
}) {
  const sidebar = props.controller;
  return (
    <ResizablePanelGroup
      class="min-h-0 flex-1"
      onLayoutChanged={(_, meta) =>
        sidebar.persistWidth(meta.isUserInteraction)
      }
    >
      <ResizablePanel
        id="sidebar"
        defaultSize={sidebar.initialWidth}
        minSize={220}
        maxSize={480}
        collapsible
        collapsedSize={0}
        panelRef={sidebar.register}
        onResize={(size) => sidebar.onResize(size.inPixels)}
      >
        <div
          class="h-full min-h-0"
          inert={sidebar.collapsed()}
          aria-hidden={sidebar.collapsed() ? "true" : undefined}
        >
          <div class="tyller-pane flex h-full min-h-0 !bg-koma-panel">
            <SidebarRail
              vertical
              agentsEnabled={sidebar.agentsEnabled()}
              view={sidebar.view()}
              onSelect={sidebar.selectView}
              changedCount={props.changedCount}
              problemCount={props.problemCount}
              desktop={props.desktop}
            />
            <Show when={sidebar.view()} keyed>
              {(view) => (
                <div class="tyller-panel-in min-h-0 min-w-0 flex-1 overflow-hidden">
                  {props.renderView(view)}
                </div>
              )}
            </Show>
          </div>
        </div>
      </ResizablePanel>
      <ResizableHandle
        aria-label="Sidebar width"
        class="w-1.5 rounded-full bg-transparent transition-colors duration-[var(--dur-fast)] after:w-4 hover:bg-koma-border"
      />
      <ResizablePanel id="workspace" defaultSize="78%" minSize="30%">
        {props.children}
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}
