import { Icon } from "@/ui/icon";
import {
  Alert02Icon,
  ComputerIcon,
  ComputerTerminal02Icon,
  Flowchart01Icon,
  FolderGitTwoIcon,
  FolderTreeIcon,
  HierarchyIcon,
  Settings01Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Loading, lazy, Show } from "solid-js";
import type { SidebarView } from "./Sidebar";
import { read, write } from "./storage";

const views = [
  { id: "explorer", label: "Files", icon: FolderTreeIcon },
  { id: "source-control", label: "Git", icon: FolderGitTwoIcon },
  { id: "problems", label: "Problems", icon: Alert02Icon },
  { id: "agents", label: "Terminals", icon: ComputerTerminal02Icon },
  { id: "diagrams", label: "Diagrams", icon: Flowchart01Icon },
  { id: "mind-maps", label: "Mind maps", icon: HierarchyIcon },
  { id: "desktop", label: "Desktop", icon: ComputerIcon },
] as const;

const RailSettings = lazy(() => import("./RailSettings"));

const orderKey = (web?: boolean) =>
  web ? "tyller.sidebar.web" : "tyller.sidebar.native";

export function SidebarRail(props: {
  vertical?: boolean;
  view: SidebarView;
  onSelect: (view: SidebarView) => void;
  changedCount?: number;
  problemCount?: number;
  desktop?: boolean;
  agentsEnabled?: boolean;
}) {
  const known = views.filter((item) => item.id !== "desktop" || props.desktop);
  const available = createMemo(() =>
    known.filter((item) => item.id !== "agents" || props.agentsEnabled),
  );
  const key = orderKey(props.desktop);
  const defaults = known.map((item) => item.id);
  const stored = read(key)?.split(",") ?? [];
  const initial = [...new Set(stored)].filter((id): id is SidebarView =>
    defaults.some((value) => value === id),
  );
  const [order, setOrder] = createSignal(initial.length ? initial : defaults);
  const [editing, edit] = createSignal(false);
  const shown = createMemo(() => {
    const list = order().flatMap((id) =>
      available().filter((v) => v.id === id),
    );
    return list.length ? list : known.filter((v) => v.id === "explorer");
  });
  const badge = (id: SidebarView) =>
    id === "source-control"
      ? (props.changedCount ?? 0)
      : id === "problems"
        ? (props.problemCount ?? 0)
        : 0;
  const text = (n: number) => (n > 99 ? "99+" : String(n));
  return (
    <div
      class={[
        "flex shrink-0 items-stretch border-koma-border bg-koma-panel",
        props.vertical
          ? "w-11 flex-col overflow-y-auto border-r py-1"
          : "h-11 border-t",
      ]}
    >
      <For each={shown()}>
        {(view) => (
          <button
            type="button"
            aria-label={view.label}
            aria-pressed={view.id === props.view ? "true" : "false"}
            title={view.label}
            // Above, it would cover the icon before this one.
            data-title-side={props.vertical ? "right" : undefined}
            aria-description={
              badge(view.id) ? String(badge(view.id)) : undefined
            }
            onClick={() => props.onSelect(view.id)}
            class={[
              "relative flex cursor-pointer items-center justify-center outline-none transition-colors duration-[var(--dur-base)] focus-visible:ring-2 focus-visible:ring-koma-accent",
              props.vertical ? "h-10 shrink-0" : "flex-1",
              view.id === props.view
                ? "text-koma-accent"
                : "text-koma-dim hover:bg-koma-hover hover:text-koma-fg",
            ]}
          >
            <span
              class={
                props.vertical
                  ? "absolute left-0 inset-y-2 w-0.5 bg-current"
                  : "absolute top-0 inset-x-3 h-0.5 bg-current"
              }
              style={{
                visibility: view.id === props.view ? "visible" : "hidden",
              }}
            />
            <span class="relative inline-flex shrink-0">
              <Icon
                icon={view.icon}
                size={18}
                strokeWidth={view.id === props.view ? 2 : 1.6}
                class="shrink-0"
              />
              <Show when={badge(view.id) > 0}>
                <span class="absolute -right-1.5 -top-1 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full border border-koma-border bg-koma-hover px-0.5 text-[8px] font-semibold leading-none tabular-nums text-koma-fg opacity-85">
                  {text(badge(view.id))}
                </span>
              </Show>
            </span>
          </button>
        )}
      </For>
      <button
        type="button"
        title="Customize sidebar"
        data-title-side={props.vertical ? "right" : undefined}
        aria-label="Customize sidebar"
        class="grid size-10 shrink-0 place-items-center self-center text-koma-dim hover:bg-koma-hover hover:text-koma-fg"
        onClick={() => edit(true)}
      >
        <Icon icon={Settings01Icon} size={16} />
      </button>
      <Show when={editing()}>
        <Loading>
          <RailSettings
            items={available()}
            order={shown().map((v) => v.id)}
            onClose={() => edit(false)}
            onSave={(ids) => {
              const first = ids[0];
              if (!first) return;
              const saved = [...ids];
              const agentsIndex = order().indexOf("agents");
              if (!props.agentsEnabled && agentsIndex >= 0 && !saved.includes("agents"))
                saved.splice(agentsIndex, 0, "agents");
              setOrder(saved);
              write(key, saved.join(","));
              if (!ids.includes(props.view)) props.onSelect(first);
              edit(false);
            }}
          />
        </Loading>
      </Show>
    </div>
  );
}
