import {
  beginTerminalResizeInteraction,
  endTerminalResizeInteraction,
} from "@/core/terminalResizeInteraction";
import { Icon } from "@/ui/icon";
import { resizeDivider } from "@/ui/resizable/layout";
import {
  CombineIcon,
  LayoutTwoColumnIcon,
  LayoutTwoRowIcon,
} from "@hugeicons/core-free-icons";
import { For, onCleanup, Show, type Element } from "solid-js";
import {
  type CardModel,
  type CardNode,
  cardStyle,
  type Divider,
  type Edge,
  FULL,
  MAX_CARDS,
} from "./cardLayout";
import { MaximizeButton } from "./MaximizeButton";
import "./panes.css";

export type CardDrop = { card: number; edge: Edge | "center" };

/** The frame, row of sub tabs and dividers of the cards; their content is drawn
 * beside it. */
export function WorkspaceCards(props: {
  model: CardModel;
  active: number | undefined;
  drop?: CardDrop;
  focus(tabId: number): void;
  /** Opens a terminal beside the card that shows this tab; absent on a phone. */
  split?(tabId: number, edge: "right" | "down"): void;
  /** Joins the card that shows this tab with its neighbour; absent on a phone. */
  join?(tabId: number): void;
  resize(splitId: number, ratios: number[]): Promise<unknown>;
  children: (card: () => CardNode) => Element;
}) {
  const model = props.model;
  return (
    <>
      <For each={model.layout()?.cards ?? []} keyed={(card) => card.tabs[0]}>
        {(card) => {
          const id = () => card().activeTabId;
          const toggleMax = () => {
            props.focus(id());
            model.setMax(model.maximized() ? undefined : id());
          };
          return (
            <div
              data-card={id()}
              data-current={
                model.many() && card().tabs.includes(props.active ?? -1)
                  ? ""
                  : undefined
              }
              data-idle={
                model.many() && !card().tabs.includes(props.active ?? -1)
                  ? ""
                  : undefined
              }
              data-drop={
                props.drop && card().tabs.includes(props.drop.card)
                  ? props.drop.edge
                  : undefined
              }
              hidden={!model.rect(id())}
              class="workspace-card"
              style={cardStyle(model.rect(id()) ?? FULL)}
            >
              {/* biome-ignore lint/a11y/noStaticElementInteractions: The maximize button does the same. */}
              <div
                class="card-header"
                onDblClick={(event) => {
                  const at = event.target as HTMLElement;
                  // Only the empty part: a tab and a button have their own use.
                  if (
                    model.many() &&
                    event.currentTarget.contains(at) &&
                    !at.closest("[data-tab-id], button")
                  )
                    toggleMax();
                }}
              >
                {props.children(card)}
                <div
                  class="card-tools"
                  data-maximized={model.maximized() ? "" : undefined}
                >
                  <Show
                    when={
                      props.split &&
                      (model.layout()?.cards.length ?? 0) < MAX_CARDS
                    }
                  >
                    <SplitButton
                      name="Split right"
                      icon={LayoutTwoColumnIcon}
                      onClick={() => props.split?.(id(), "right")}
                    />
                    <SplitButton
                      name="Split down"
                      icon={LayoutTwoRowIcon}
                      onClick={() => props.split?.(id(), "down")}
                    />
                  </Show>
                  <Show when={props.join && model.many()}>
                    <SplitButton
                      name="Join with neighbouring card"
                      icon={CombineIcon}
                      onClick={() => props.join?.(id())}
                    />
                  </Show>
                  <Show when={model.many()}>
                    <MaximizeButton
                      maximized={model.maximized()}
                      onClick={toggleMax}
                    />
                  </Show>
                </div>
              </div>
            </div>
          );
        }}
      </For>
      <For
        each={model.maximized() ? [] : (model.layout()?.dividers ?? [])}
        keyed={(item) => `${item.split.id}-${item.index}`}
      >
        {(item) => (
          <CardDivider item={item()} model={model} resize={props.resize} />
        )}
      </For>
    </>
  );
}

function SplitButton(props: {
  name: string;
  icon: typeof LayoutTwoRowIcon;
  onClick(): void;
}) {
  return (
    <button
      type="button"
      aria-label={props.name}
      title={props.name}
      class="card-split grid size-6 shrink-0 place-items-center rounded-md text-koma-dim outline-none transition-colors hover:bg-koma-hover hover:text-koma-fg focus-visible:ring-2 focus-visible:ring-koma-accent/60"
      onClick={() => props.onClick()}
    >
      <Icon icon={props.icon} size={13} strokeWidth={1.75} />
    </button>
  );
}

function CardDivider(props: {
  item: Divider;
  model: CardModel;
  resize(splitId: number, ratios: number[]): Promise<unknown>;
}) {
  const row = () => props.item.split.dir === "row";
  const gesture = {};
  let drag:
    | { pointer: number; start: number; size: number; item: Divider; next?: number[] }
    | undefined;
  const end = () => {
    drag = undefined;
    endTerminalResizeInteraction(gesture);
  };
  onCleanup(end);
  const position = (event: PointerEvent) =>
    row() ? event.clientX : event.clientY;
  const moved = ({ split, index }: Divider, delta: number) =>
    resizeDivider(
      split.ratios.map((n) => n * 100),
      split.ratios.map(() => ({ min: 10, max: 100 })),
      index,
      delta,
    ).map((n) => n / 100);
  const show = ({ split }: Divider, ratios: number[]) =>
    props.model.setEdit({ id: split.id, from: [...split.ratios], ratios });
  const commit = (item: Divider, ratios: number[]) => {
    show(item, ratios);
    void props
      .resize(item.split.id, ratios)
      .then((ok) => ok === false && props.model.setEdit(undefined));
  };
  const before = () =>
    props.item.split.ratios
      .slice(0, props.item.index)
      .reduce((a, b) => a + b, 0);
  return (
    <div
      role="separator"
      tabindex={0}
      aria-label={row() ? "Resize columns" : "Resize rows"}
      aria-orientation={row() ? "vertical" : "horizontal"}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(before() * 100)}
      title="Drag to resize · double-click to reset"
      class="card-divider"
      style={cardStyle(props.item.line)}
      onPointerDown={(event) => {
        if (event.button !== 0 || drag) return;
        const axis = row() ? "width" : "height";
        const box = event.currentTarget.parentElement?.getBoundingClientRect();
        const size = ((box?.[axis] ?? 0) * props.item.parent[axis]) / 100;
        if (!size) return;
        event.currentTarget.setPointerCapture?.(event.pointerId);
        drag = { pointer: event.pointerId, start: position(event), size, item: props.item };
        beginTerminalResizeInteraction(gesture);
      }}
      onPointerMove={(event) => {
        if (drag?.pointer !== event.pointerId) return;
        drag.next = moved(drag.item, ((position(event) - drag.start) * 100) / drag.size);
        show(drag.item, drag.next);
      }}
      onPointerUp={(event) => {
        if (drag?.pointer !== event.pointerId) return;
        const { item, next } = drag;
        end();
        if (next) commit(item, next);
      }}
      onLostPointerCapture={(event) => {
        if (drag?.pointer !== event.pointerId) return;
        end();
        props.model.setEdit(undefined);
      }}
      onDblClick={() => {
        const { ratios } = props.item.split;
        commit(props.item, ratios.map(() => 1 / ratios.length));
      }}
      onKeyDown={(event) => {
        const delta =
          event.key === (row() ? "ArrowLeft" : "ArrowUp")
            ? -5
            : event.key === (row() ? "ArrowRight" : "ArrowDown")
              ? 5
              : 0;
        if (!delta) return;
        event.preventDefault();
        event.stopPropagation();
        commit(props.item, moved(props.item, delta));
      }}
    />
  );
}
