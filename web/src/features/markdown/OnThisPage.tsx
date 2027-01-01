import { Icon } from "@/ui/icon";
import { ArrowDown01Icon, Cancel01Icon } from "@hugeicons/core-free-icons";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  buildOutlineModel,
  formatDepthLabel,
  type TocHeading,
} from "./useMarkdownHeadings";

/** Below this pane width the outline would squeeze the text, so it hides. */
export const OUTLINE_MIN_WIDTH = 480;

const MAX_LEVELS = [1, 2, 3, 4, 5, 6];

function rowPaddingLeft(depth: number): number {
  return 6 + depth * 12;
}

function depthTone(depth: number): string {
  return depth === 0 ? "font-medium text-foreground" : "text-muted-foreground";
}

function DepthMenu(props: {
  maxHeadingLevel: number;
  onChange: (level: number) => void;
  canCollapseAll: boolean;
  canExpandAll: boolean;
  onCollapseAll: () => void;
  onExpandAll: () => void;
  onHide: () => void;
}) {
  const [open, setOpen] = createSignal(false);
  let ref: HTMLDivElement | undefined;

  createEffect(() => open(), (isOpen) => {
    if (!isOpen) return;
    const close = (event: MouseEvent) => {
      if (ref && !ref.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    onCleanup(() => document.removeEventListener("mousedown", close));
  });

  return (
    <div ref={ref} class="relative shrink-0">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        aria-expanded={open() ? "true" : "false"}
        title="Outline options"
        class="flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] font-medium uppercase tracking-wide text-muted-foreground hover:bg-accent hover:text-accent-foreground"
      >
        {formatDepthLabel(props.maxHeadingLevel)}
        <Icon icon={ArrowDown01Icon} size={10} strokeWidth={2.5} />
      </button>
      <Show when={open()}>
        <div
          role="menu"
          class="absolute end-0 top-full z-20 mt-1 w-44 rounded-md border border-border bg-popover p-1 shadow-md"
        >
          <For each={MAX_LEVELS}>
            {(level) => (
              <button
                type="button"
                role="menuitemradio"
                aria-checked={level === props.maxHeadingLevel ? "true" : "false"}
                onClick={() => {
                  props.onChange(level);
                  setOpen(false);
                }}
                class={[
                  "flex w-full items-center rounded-md px-2 py-1 text-left text-[12px] pointer-coarse:min-h-8 hover:bg-accent hover:text-accent-foreground",
                  level === props.maxHeadingLevel ? "font-medium text-foreground" : "text-muted-foreground",
                ].join(" ")}
              >
                {formatDepthLabel(level)}
              </button>
            )}
          </For>
          <div class="my-1 h-px bg-border" />
          <button
            type="button"
            role="menuitem"
            disabled={!props.canCollapseAll}
            onClick={() => {
              props.onCollapseAll();
              setOpen(false);
            }}
            class="w-full rounded-md px-2 py-1 text-left text-[12px] pointer-coarse:min-h-8 hover:bg-accent hover:text-accent-foreground disabled:opacity-40"
          >
            Collapse all
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!props.canExpandAll}
            onClick={() => {
              props.onExpandAll();
              setOpen(false);
            }}
            class="w-full rounded-md px-2 py-1 text-left text-[12px] pointer-coarse:min-h-8 hover:bg-accent hover:text-accent-foreground disabled:opacity-40"
          >
            Expand all
          </button>
          <div class="my-1 h-px bg-border" />
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              props.onHide();
              setOpen(false);
            }}
            class="w-full rounded-md px-2 py-1 text-left text-[12px] pointer-coarse:min-h-8 hover:bg-accent hover:text-accent-foreground"
          >
            Hide outline
          </button>
        </div>
      </Show>
    </div>
  );
}

export function OnThisPage(props: {
  headings: TocHeading[];
  activeHeadingId?: string;
  onNavigate: (heading: TocHeading) => void;
  onHide?: () => void;
}) {
  const [collapsedKeys, setCollapsedKeys] = createSignal<Set<string>>(new Set());
  const [maxHeadingLevel, setMaxHeadingLevel] = createSignal(3);

  const visible = createMemo(() => props.headings.filter((h) => h.level <= maxHeadingLevel()));
  const model = createMemo(() => buildOutlineModel(visible(), collapsedKeys()));
  const activeRowId = createMemo(() => {
    const activeHeadingId = props.activeHeadingId;
    return (activeHeadingId && model().visibleIdFor.get(activeHeadingId)) || activeHeadingId;
  });

  const toggleCollapsed = (key: string) => {
    setCollapsedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const collapsedParentCount = createMemo(() => model().parentKeys.filter((key) => collapsedKeys().has(key)).length);
  const hiddenCount = createMemo(() => props.headings.length - visible().length);
  const showCollapseAll = createMemo(() => model().parentKeys.length > 0);

  return (
    <div class="flex h-full min-h-0 flex-col">
      <div class="flex items-center justify-between gap-1 border-b border-border/60 pb-1.5">
        <span class="truncate text-[10px] font-semibold uppercase tracking-[0.08em] text-muted-foreground">
          On this page
        </span>
        <div class="flex items-center gap-0.5">
          <DepthMenu
            maxHeadingLevel={maxHeadingLevel()}
            onChange={setMaxHeadingLevel}
            canCollapseAll={showCollapseAll() && collapsedParentCount() < model().parentKeys.length}
            canExpandAll={collapsedParentCount() > 0}
            onCollapseAll={() => setCollapsedKeys(new Set(model().parentKeys))}
            onExpandAll={() => setCollapsedKeys(new Set())}
            onHide={() => props.onHide?.()}
          />
          <Show when={props.onHide}>
            <button
              type="button"
              onClick={() => props.onHide?.()}
              title="Hide outline"
              aria-label="Hide outline"
              class="grid size-6 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground"
            >
              <Icon icon={Cancel01Icon} size={11} strokeWidth={2.5} />
            </button>
          </Show>
        </div>
      </div>

      <Show
        when={visible().length > 0}
        fallback={
          <div class="px-2 py-3 text-[12px] text-muted-foreground">
            {hiddenCount() > 0 ? (
              <button
                type="button"
                class="underline hover:text-foreground"
                onClick={() => setMaxHeadingLevel(6)}
              >
                {hiddenCount()} deeper heading{hiddenCount() === 1 ? "" : "s"} hidden — show all
              </button>
            ) : (
              "No headings"
            )}
          </div>
        }
      >
        <div class="flex min-h-0 flex-1 flex-col gap-px overflow-y-auto py-1" role="tree" aria-label="Headings">
          <For each={model().rows}>
            {(row) => {
              const active = () => activeRowId() === row.heading.id;
              return (
                <div
                  class="group/row flex items-stretch rounded-md pr-1"
                  style={{ "padding-left": `${rowPaddingLeft(row.depth)}px` }}
                  role="none"
                >
                  {row.hasChildren ? (
                    <button
                      type="button"
                      tabindex={-1}
                      aria-label={`${row.isCollapsed ? "Expand" : "Collapse"} ${row.heading.text}`}
                      aria-expanded={row.isCollapsed ? "false" : "true"}
                      onClick={() => toggleCollapsed(row.key)}
                      class="flex size-6 shrink-0 items-center justify-center self-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                    >
                      <Icon
                        icon={ArrowDown01Icon}
                        size={12}
                        strokeWidth={2}
                        class={row.isCollapsed ? "-rotate-90 transition-transform duration-150" : "transition-transform duration-150"}
                      />
                    </button>
                  ) : (
                    <span class="w-6 shrink-0" aria-hidden="true" />
                  )}
                  <button
                    type="button"
                    onClick={() => props.onNavigate(row.heading)}
                    title={row.heading.text}
                    role="treeitem"
                    aria-selected={active() ? "true" : "false"}
                    aria-expanded={row.hasChildren ? (!row.isCollapsed ? "true" : "false") : undefined}
                    aria-current={active() ? "location" : undefined}
                    class={[
                      "min-w-0 flex-1 truncate rounded-md px-1 py-1 text-left text-[13px] leading-5 outline-none transition-colors",
                      "focus-visible:ring-1 focus-visible:ring-ring",
                      active()
                        ? "bg-primary/10 font-medium text-primary"
                        : `${depthTone(row.depth)} hover:bg-accent hover:text-accent-foreground`,
                    ].join(" ")}
                  >
                    {row.heading.text}
                    {row.isCollapsed && row.hiddenCount > 0 && (
                      <span class="ms-1 text-[11px] text-muted-foreground">+{row.hiddenCount}</span>
                    )}
                  </button>
                </div>
              );
            }}
          </For>
        </div>
      </Show>
    </div>
  );
}
