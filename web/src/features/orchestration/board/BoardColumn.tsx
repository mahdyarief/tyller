import { cn } from "@/core/utils";
import { Button } from "@/ui/button";
import { ScrollArea } from "@/ui/scroll-area";
import {
  createEffect,
  createMemo,
  createSignal,
  type Element,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import type { OlderCards } from "./boardOlder";
import {
  type BoardCard,
  type BoardView,
  type COLUMNS,
  type ListView,
  PAGE,
} from "./boardState";
import Card from "./Card";

export default function BoardColumn(props: {
  column: (typeof COLUMNS)[number];
  cards: readonly BoardCard[];
  /** There are more that were not read yet. */
  older?: OlderCards;
  /** The one a phone shows. */
  current: boolean;
  obscured?: boolean;
  onVisible?: BoardView["onVisible"];
  showSpace: boolean;
  opening?: string;
  outdated?: (key: string) => boolean;
  now: number;
  minute: number;
  /** How far the person had come; kept up to date here. */
  view: ListView;
  onLimit?: (limit: number) => void;
  footer?: () => Element;
  /** Every Space was read once, so the place in the list can be found again. */
  ready: boolean;
  open: (card: BoardCard) => void;
}) {
  const view = untrack(() => props.view);
  const [limit, setLimit] = createSignal(view.limit || PAGE);
  let list!: HTMLDivElement;
  let top = view.top;
  createEffect(
    () => props.ready,
    (ready) => {
      if (!ready || !top) return;
      list.scrollTop = top;
      top = 0;
    },
  );
  // Use the same page and column as the list below. A count in a hidden
  // phone tab, a stale reply or a card below the scrollport is not a view.
  const page = () => props.cards.slice(0, limit());
  const attention = () => props.column.id === "needs_you";
  const report = untrack(() => attention() && props.onVisible);
  if (report) {
    const [visible, setVisible] = createSignal<ReadonlySet<string>>(new Set());
    const cards = createMemo(() =>
      props.obscured
        ? []
        : page().filter((card) => !props.outdated?.(card.space.key)),
    );
    const observed = typeof IntersectionObserver !== "undefined";
    // Refresh the reported revisions without restarting observation when
    // the same keyed rows stay mounted.
    const keys = createMemo(() => cards().map((card) => card.key), {
      equals: (a, b) =>
        a.length === b.length && a.every((key, i) => key === b[i]),
    });
    if (observed)
      createEffect(keys, (keys) => {
        const seen = new Set<string>();
        setVisible(new Set<string>());
        if (!keys.length) return;
        let active = true;
        const observer = new IntersectionObserver(
          (entries) => {
            if (!active) return;
            for (const entry of entries) {
              const key = entry.target.getAttribute("data-board-card");
              if (!key) continue;
              if (entry.isIntersecting && entry.intersectionRatio >= 0.01)
                seen.add(key);
              else seen.delete(key);
            }
            setVisible(new Set(seen));
          },
          { threshold: 0.01 },
        );
        for (const card of list.querySelectorAll("[data-board-card]"))
          observer.observe(card);
        return () => {
          active = false;
          observer.disconnect();
        };
      });
    createEffect(
      () => cards().filter((card) => !observed || visible().has(card.key)),
      (shown) => {
        report(shown);
      },
    );
    onCleanup(() => report([]));
  }
  const showMore = () => {
    view.limit = limit() + PAGE;
    setLimit(view.limit);
    props.onLimit?.(view.limit);
  };
  return (
    <section
      aria-label={props.column.label}
      data-column={props.column.id}
      class={cn(
        "flex min-h-0 min-w-0 flex-col gap-2",
        !props.current && "max-md:hidden",
      )}
    >
      {/* On a phone the switcher above says the same. */}
      <h3
        class={cn(
          "flex items-center justify-between gap-2 px-1 text-sm font-semibold max-md:sr-only",
          attention() && props.cards.length > 0 && "text-(--board-decision)",
        )}
      >
        <span>{props.column.label}</span>
        <span class="font-normal tabular-nums">
          {props.cards.length}
          {props.older ? "+" : ""}
        </span>
      </h3>
      <ScrollArea
        class="min-h-0 flex-1"
        viewportProps={{
          ref: (element) => {
            list = element;
          },
          onScroll: () => {
            view.top = list.scrollTop;
          },
        }}
      >
        <Show
          when={props.cards.length}
          fallback={
            <p class="px-0.5 py-1 text-xs text-koma-dim">
              {props.column.empty}
            </p>
          }
        >
          <ul class="grid grid-cols-1 gap-2 p-0.5">
            <For each={page()} keyed={(card) => card.key}>
              {(card) => (
                <Card
                  card={card()}
                  attention={attention()}
                  outdated={props.outdated?.(card().space.key)}
                  showSpace={props.showSpace}
                  opening={props.opening === card().key}
                  now={props.now}
                  minute={props.minute}
                  open={props.open}
                />
              )}
            </For>
          </ul>
          <Show when={props.cards.length > limit()}>
            <Button size="sm" variant="ghost" onClick={showMore}>
              Show {Math.min(PAGE, props.cards.length - limit())} more
            </Button>
          </Show>
        </Show>
        <Show when={props.cards.length <= limit() && props.older}>
          {(older) => (
            <>
              <Show when={older().error}>
                <p
                  role="alert"
                  class="px-0.5 py-1 text-xs break-words text-destructive"
                >
                  {older().error}
                </p>
              </Show>
              <Button
                size="sm"
                variant="ghost"
                disabled={older().loading}
                onClick={() => {
                  showMore();
                  older().load();
                }}
              >
                {older().error ? "Try again" : "Show more"}
              </Button>
            </>
          )}
        </Show>
        {props.footer?.()}
      </ScrollArea>
    </section>
  );
}
