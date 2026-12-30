import { WindowControls } from "@/app/WindowControls";
import type { AgentEntity, AgentsSummary, PendingPermission } from "@/core/commands";
import { IS_MAC, USE_CUSTOM_WINDOW_CONTROLS } from "@/core/platform";
import type { SearchTarget } from "@/core/searchTarget";
import { NotificationBell } from "@/features/header/NotificationBell";
import {
  SearchInline,
} from "@/features/header/SearchInline";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import {
  CommandIcon,
  Settings01Icon,
  SidebarLeftIcon,
} from "@hugeicons/core-free-icons";
import { type Accessor, createSignal, type Element, onSettled } from "solid-js";

export type WebDecision = { tabId: number; leafId: number; agent?: string; permission: PendingPermission };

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
  const [compact, setCompact] = createSignal(false);
  let root!: HTMLDivElement;

  onSettled(() => {
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setCompact(entry.contentRect.width < COMPACT_WIDTH);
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

  return (
    <div
      ref={root}
      data-tauri-drag-region=""
      class={`hit-dense [--hit-height:36px] flex h-11 shrink-0 items-center gap-0 sm:gap-1 md:gap-1.5 sm:h-9 sm:border-b border-koma-border max-sm:shadow-[inset_0_-1px_var(--sidebar-border)] bg-koma-panel select-none ${IS_MAC ? "pr-2 pl-20" : "pr-0 sm:pl-2"}`}
    >
      <div class="flex shrink-0 items-center gap-0.5">
        <Button
          onClick={() => props.onToggleSidebar()}
          title="Toggle sidebar"
          aria-label="Toggle sidebar"
          aria-expanded={props.sidebarOpen ? "true" : "false"}
          variant="ghost"
          size="icon-sm"
          class="text-koma-dim hover:bg-koma-hover hover:text-koma-fg aria-expanded:bg-transparent aria-expanded:text-koma-dim aria-expanded:hover:bg-koma-hover aria-expanded:hover:text-koma-fg"
        >
          <Icon icon={SidebarLeftIcon} size={18} strokeWidth={1.75} />
        </Button>
        {/* Shown in /app/ too, idle there: the browser runs neither. */}
        <Button
          size="icon-sm"
          variant="ghost"
          disabled={!props.onOpenCommandPalette}
          onClick={() => props.onOpenCommandPalette?.()}
          title={
            props.onOpenCommandPalette
              ? "Command palette"
              : "Command palette is only on the desktop"
          }
          aria-label="Command palette"
          class="text-koma-dim hover:bg-koma-hover hover:text-koma-fg"
        >
          <Icon icon={CommandIcon} size={14} strokeWidth={1.75} />
        </Button>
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
        <div data-tauri-drag-region="" class="h-full min-w-2 flex-1 max-md:hidden" />
      </div>

      <SearchInline
        target={props.searchTarget}
        shortcut={props.searchShortcut}
        registerFocus={props.registerSearchFocus}
      />
      {IS_MAC && notifications()}
      {props.agentsButton?.(compact)}
      <Button
        variant="ghost"
        size="icon"
        class="text-koma-dim hover:bg-koma-hover hover:text-koma-fg"
        disabled={!props.onOpenSettings}
        onClick={() => props.onOpenSettings?.()}
        title={
          props.onOpenSettings ? "Settings" : "Settings are only on the desktop"
        }
        aria-label="Settings"
      >
        <Icon icon={Settings01Icon} size={15} strokeWidth={1.75} />
      </Button>
      {USE_CUSTOM_WINDOW_CONTROLS && (
        <>
          <span class="ml-1 h-5 w-px shrink-0 bg-koma-border" />
          <WindowControls />
        </>
      )}
    </div>
  );
}
