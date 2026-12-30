import "./header.css";
import { WindowControls } from "@/app/WindowControls";
import type {
  AgentEntity,
  AgentsSummary,
  PendingPermission,
} from "@/core/commands";
import { IS_MAC, USE_CUSTOM_WINDOW_CONTROLS } from "@/core/platform";
import type { SearchTarget } from "@/core/searchTarget";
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
  // Seven direct buttons plus Spaces and the main strip need at least 444px.
  const phone = () => width() < 480;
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

  const action = (
    label: "Command palette" | "Settings",
    close?: () => void,
  ) => {
    const settings = label === "Settings";
    const run = () =>
      settings ? props.onOpenSettings : props.onOpenCommandPalette;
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
        title={
          run()
            ? label
            : settings
              ? "Settings are only on the desktop"
              : "Command palette is only on the desktop"
        }
        aria-label={label}
      >
        <Icon
          icon={settings ? Settings01Icon : CommandIcon}
          size={settings ? 15 : 14}
          strokeWidth={1.75}
        />
        {close && label}
      </Button>
    );
  };

  return (
    <div
      ref={root}
      data-tauri-drag-region=""
      class={`workspace-header hit-dense ${IS_MAC ? "pr-2 pl-20" : "pr-0 sm:pl-2"}`}
    >
      <div class="flex shrink-0 items-center sm:gap-0.5">
        <Button
          onClick={() => props.onToggleSidebar()}
          title="Toggle sidebar"
          aria-label="Toggle sidebar"
          aria-expanded={props.sidebarOpen ? "true" : "false"}
          variant="ghost"
          size="icon-sm"
          class="header-action"
        >
          <Icon icon={SidebarLeftIcon} size={18} strokeWidth={1.75} />
        </Button>
        {!phone() && action("Command palette")}
        {!IS_MAC && notifications()}
      </div>

      <span
        class={`${IS_MAC ? "mr-1.5" : "mx-1.5"} h-4 w-px shrink-0 rounded-full bg-koma-border max-md:hidden`}
      />

      {/* biome-ignore lint/a11y/noStaticElementInteractions: Prevent the native Reload menu on the tab strip. */}
      <div
        class="flex min-w-0 flex-1 items-center sm:gap-1 md:gap-2"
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
          phone()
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
      {!phone() && action("Settings")}
      {USE_CUSTOM_WINDOW_CONTROLS && (
        <>
          <span class="ml-1 h-5 w-px shrink-0 bg-koma-border" />
          <WindowControls />
        </>
      )}
    </div>
  );
}
