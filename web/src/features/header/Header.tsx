import "./header.css";
import { WindowControls } from "@/app/WindowControls";
import type {
  AgentEntity,
  AgentsSummary,
  PendingPermission,
} from "@/core/commands";
import { IS_MAC, USE_CUSTOM_WINDOW_CONTROLS } from "@/core/platform";
import type { SearchTarget } from "@/core/searchTarget";
import { useCoarsePointer } from "@/core/useNarrowViewport";
import { NotificationBell } from "@/features/header/NotificationBell";
import { SearchInline } from "@/features/header/SearchInline";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import {
  CommandIcon,
  Settings01Icon,
  SidebarLeftIcon,
} from "@hugeicons/core-free-icons";
import { type Accessor, createSignal, type Element, onSettled } from "solid-js";

export type WebDecision = {
  tabId: number;
  leafId: number;
  agent?: string;
  permission: PendingPermission;
};

type Props = {
  webDecisions?: readonly WebDecision[];
  sidebarOpen?: boolean;
  onToggleSidebar: () => void;
  onOpenCommandPalette?: () => void;
  onOpenSettings?: () => void;
  onActivateAgent: (tabId: number, leafId: number) => void;
  agents?: AgentsSummary;
  agentEntities?: readonly AgentEntity[];
  spaceSwitcher?: Element;
  renderTabs: (compact: Accessor<boolean>) => Element;
  searchTarget?: SearchTarget | null;
  searchShortcut?: string;
  registerSearchFocus?: (focus: (() => void) | undefined) => void;
  /** The Coordinator header button, rendered left of Settings. */
  agentsButton?: (compact: Accessor<boolean>) => Element;
};

const COMPACT_WIDTH = 720;

export function Header(props: Props) {
  const [width, setWidth] = createSignal(Infinity);
  const compact = () => width() < COMPACT_WIDTH;
  // Keep the direct tools while Spaces and a compact main tab fit.
  // On touch each tool takes 44 px, so the room runs out sooner.
  const coarse = useCoarsePointer();
  const groupTools = () => width() < (coarse() ? 480 : 348);
  let root!: HTMLDivElement;

  onSettled(() => {
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
    observer.observe(root);
    return () => observer.disconnect();
  });

  const notifications = () => (
    <NotificationBell
      webDecisions={props.webDecisions}
      summary={props.agents}
      entities={props.agentEntities}
      onActivate={props.onActivateAgent}
    />
  );

  const actions = {
    "Toggle sidebar": [SidebarLeftIcon, 18, () => props.onToggleSidebar],
    "Command palette": [
      CommandIcon,
      14,
      () => props.onOpenCommandPalette,
      "Command palette is only on the desktop",
    ],
    Settings: [
      Settings01Icon,
      15,
      () => props.onOpenSettings,
      "Settings are only on the desktop",
    ],
  } as const;
  const expanded = () => (props.sidebarOpen ? "true" : "false");
  const action = (label: keyof typeof actions, close?: () => void) => {
    const [icon, size, run, unavailable] = actions[label];
    return (
      <Button
        variant="ghost"
        size={close ? "default" : "icon"}
        class={close ? "max-sm:min-h-11 justify-start" : "header-action"}
        disabled={!run()}
        onClick={() => {
          close?.();
          run()?.();
        }}
        title={run() ? label : unavailable}
        aria-label={label}
        aria-expanded={label === "Toggle sidebar" ? expanded() : undefined}
      >
        <Icon icon={icon} size={size} strokeWidth={1.75} />
        {close && label}
      </Button>
    );
  };

  return (
    <div
      ref={root}
      data-tauri-drag-region=""
      class={`workspace-header hit-dense ${IS_MAC ? "pr-2 pl-20" : "pr-0 pl-2"}`}
    >
      <div class="header-start">
        {action("Toggle sidebar")}
        {!groupTools() && action("Command palette")}
        {!IS_MAC && notifications()}
      </div>

      {/* biome-ignore lint/a11y/noStaticElementInteractions: Prevent the native Reload menu on the tab strip. */}
      <div
        class="header-tabs"
        onContextMenu={(event) => event.preventDefault()}
        data-tauri-drag-region=""
      >
        {props.spaceSwitcher}
        {props.renderTabs(compact)}
        <div
          data-tauri-drag-region=""
          class="h-full min-w-2 flex-1 max-md:hidden"
        />
      </div>

      <SearchInline
        tools={
          groupTools()
            ? (close) => (
                <>
                  {action("Command palette", close)}
                  {action("Settings", close)}
                </>
              )
            : undefined
        }
        target={props.searchTarget}
        shortcut={props.searchShortcut}
        registerFocus={props.registerSearchFocus}
      />
      {IS_MAC && notifications()}
      {props.agentsButton?.(compact)}
      {!groupTools() && action("Settings")}
      {USE_CUSTOM_WINDOW_CONTROLS && (
        <>
          <span class="ml-1 h-5 w-px shrink-0 bg-koma-border" />
          <WindowControls />
        </>
      )}
    </div>
  );
}
