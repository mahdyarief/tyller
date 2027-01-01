import type {
  SpaceMeta_Serialize,
  SpaceView_Serialize,
  Tab_Serialize,
  TabEdge,
} from "@/core/commands";
import { useTopic } from "@/core/state";
import { type TabAgents, TabIcon, tabLabel } from "@/features/tabs";
import { Icon } from "@/ui/icon";
import { MenuActions } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import {
  Cancel01Icon,
  type Delete02Icon,
  MoreHorizontalIcon,
} from "@hugeicons/core-free-icons";
import type { JSX } from "@solidjs/web";
import { Show, untrack } from "solid-js";
import type { Source, Target } from "./spaceListState";
import { edgeFor } from "./spaceListState";

const colors = [
  "oklch(0.62 0.17 254)",
  "oklch(0.60 0.18 296)",
  "oklch(0.65 0.16 162)",
  "oklch(0.74 0.16 78)",
  "oklch(0.64 0.20 18)",
  "oklch(0.68 0.13 212)",
  "oklch(0.68 0.18 44)",
  "oklch(0.66 0.19 350)",
];

function accent(space: SpaceMeta_Serialize) {
  return colors[space.color ?? -1] ?? "var(--primary)";
}

export function SpaceAvatar(props: { space: SpaceMeta_Serialize; active: boolean }) {
  return (
    <span
      aria-hidden="true"
      class={[
        "flex size-5 shrink-0 items-center justify-center rounded-[5px] text-[10px] font-semibold leading-none ring-1 ring-inset",
        props.active
          ? "ring-transparent"
          : "ring-border/50 text-muted-foreground",
      ]}
      style={
        props.active
          ? {
              color: accent(props.space),
              "background-color": `color-mix(in oklch, ${accent(props.space)} 16%, transparent)`,
              "box-shadow": `inset 0 0 0 1px color-mix(in oklch, ${accent(props.space)} 35%, transparent)`,
            }
          : undefined
      }
    >
      {props.space.name.trim()[0]?.toUpperCase() || "?"}
    </span>
  );
}

export function ConnectedSpace(props: {
  id: string;
  here: boolean;
  view: SpaceView_Serialize | undefined;
  /** `tabs` is undefined until the host has answered. */
  children: (
    tabs: () => readonly Tab_Serialize[] | undefined,
  ) => JSX.Element;
}) {
  const topic = useTopic(`space:${untrack(() => props.id)}`);
  const tabs = () =>
    !props.here
      ? []
      : (props.view ?? (topic.value as SpaceView_Serialize | null | undefined))
          ?.tabs;
  return props.children(tabs);
}

function subtitle(tab: Tab_Serialize) {
  if (tab.kind === "terminal")
    return (
      tab.cwd?.split(/[\\/]/).filter(Boolean).slice(-2).join("/") || tab.cwd
    );
  if (tab.kind === "editor" || tab.kind === "markdown")
    return tab.path.split(/[\\/]/).filter(Boolean).at(-2);
}

export function TabRow(props: {
  tab: Tab_Serialize;
  /** Its name in the tab bar, also when two tabs have the same title. */
  name?: string;
  agents?: TabAgents;
  dragging: Source | undefined;
  drop: Target | undefined;
  onStart(event: PointerEvent): void;
  onMove(event: PointerEvent): void;
  onEnd(event: PointerEvent, activate?: () => void): void;
  onJump(): void;
  onClose(): void;
}) {
  return (
    <div
      data-drop="tab"
      data-tab-id={props.tab.id}
      class={[
        "group/tab relative flex select-none items-center gap-2 rounded-md px-2 py-1 transition-colors hover:bg-accent/50 pointer-coarse:min-h-11 pointer-coarse:py-0 pointer-coarse:pr-0",
        props.dragging?.kind === "tab" &&
          props.dragging.id === props.tab.id &&
          "opacity-50",
      ]}
    >
      <Show when={edgeFor(props.drop, "tab", props.tab.id)}>
        {(edge) => <DropLine edge={edge()} />}
      </Show>
      <TabIcon tab={props.tab} agents={props.agents} />
      <button
        type="button"
        class="-my-1 flex min-h-6 min-w-0 flex-1 cursor-pointer flex-col justify-center rounded-md text-left pointer-coarse:my-0 pointer-coarse:min-h-11 outline-none focus-visible:ring-2 focus-visible:ring-primary"
        onPointerDown={props.onStart}
        onPointerMove={props.onMove}
        onPointerUp={(event) => props.onEnd(event, props.onJump)}
        onPointerCancel={props.onEnd}
        onLostPointerCapture={props.onEnd}
        onClick={(event) => {
          if (event.detail === 0) props.onJump();
        }}
      >
        <span
          data-tab-label
          class="w-full truncate text-[11.5px] leading-tight"
        >
          {props.name ?? tabLabel(props.tab)}
        </span>
        <Show when={subtitle(props.tab)}>
          <span class="w-full truncate text-[9.5px] leading-tight text-muted-foreground">
            {subtitle(props.tab)}
          </span>
        </Show>
      </button>
      <button
        type="button"
        aria-label="Close tab"
        class="-my-1 flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground opacity-0 transition-opacity pointer-coarse:my-0 pointer-coarse:size-11 pointer-coarse:opacity-100 hover:bg-accent hover:text-foreground group-focus-within/tab:opacity-70 group-hover/tab:opacity-70 hover:opacity-100"
        onClick={props.onClose}
      >
        <Icon icon={Cancel01Icon} size={11} strokeWidth={2} />
      </button>
    </div>
  );
}

export function DropLine(props: { edge: TabEdge }) {
  return (
    <span
      aria-hidden="true"
      class={[
        "pointer-events-none absolute inset-x-1 z-10 h-0.5 rounded-full bg-primary",
        props.edge === "before"
          ? "top-0 -translate-y-1/2"
          : "bottom-0 translate-y-1/2",
      ]}
    />
  );
}

export type RowActionProps = {
  icon: typeof Delete02Icon;
  label: string;
  destructive?: boolean;
  disabled?: boolean;
  select(): void;
};

export function RowAction(props: RowActionProps) {
  return (
    <button
      type="button"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      onClick={() => props.select()}
      class={[
        "flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors disabled:pointer-events-none disabled:opacity-50",
        props.destructive
          ? "hover:bg-destructive/10 hover:text-destructive"
          : "hover:bg-accent hover:text-foreground",
      ]}
    >
      <Icon icon={props.icon} size={13} strokeWidth={1.75} />
    </button>
  );
}

/** Touch: one 44 px target per Space, and Delete apart from the rest. */
export function SpaceMenu(props: {
  name: string;
  actions(): readonly RowActionProps[];
}) {
  return (
    <DropdownMenu
      label={`Actions for ${props.name}`}
      align="end"
      trigger={(trigger) => (
        <button
          type="button"
          id={trigger.triggerId}
          aria-label={`Actions for ${props.name}`}
          aria-haspopup="menu"
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-controls={trigger.open() ? trigger.id : undefined}
          class="grid size-7 shrink-0 pointer-coarse:size-11 place-items-center rounded-md text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-primary"
          onClick={trigger.toggle}
          onKeyDown={trigger.onKeyDown}
        >
          <Icon icon={MoreHorizontalIcon} size={16} strokeWidth={1.75} />
        </button>
      )}
    >
      {() => (
        <MenuActions
          itemClass="pointer-coarse:min-h-11"
          actions={() =>
            props
              .actions()
              .flatMap((action) =>
                action.destructive
                  ? [{ label: "Remove", kind: "separator" as const }, action]
                  : [action],
              )
          }
        />
      )}
    </DropdownMenu>
  );
}
