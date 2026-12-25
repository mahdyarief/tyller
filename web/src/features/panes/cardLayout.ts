import type { TabGroup, WorkspaceLayout } from "@/core/commands";
import { createEffect, createMemo, createSignal } from "solid-js";

export type CardNode = Extract<WorkspaceLayout, { kind: "card" }>;
type CardSplit = Extract<WorkspaceLayout, { kind: "split" }>;
/** In percent of the place all cards share. */
export type Rect = { left: number; top: number; width: number; height: number };
export type Divider = { split: CardSplit; index: number; parent: Rect; line: Rect };
/** Sizes shown while a divider moves, until the host sends other ones than `from`. */
export type SizeEdit = { id: number; from: readonly number[]; ratios: number[] };
export type Edge = "left" | "right" | "up" | "down";
export const FULL: Rect = { left: 0, top: 0, width: 100, height: 100 };
export const MAX_CARDS = 4;

const same = (a: readonly number[], b: readonly number[]) =>
  a.length === b.length && a.every((value, index) => value === b[index]);

/**
 * Where every card and divider goes. The tabs themselves stay in their own DOM
 * nodes: only these rectangles change, so no terminal is built again.
 */
export function projectCards(node: WorkspaceLayout, edit?: SizeEdit) {
  const cards: CardNode[] = [];
  const rects = new Map<number, Rect>();
  const dividers: Divider[] = [];
  function visit(next: WorkspaceLayout, rect: Rect) {
    if (next.kind === "card") {
      cards.push(next);
      rects.set(next.activeTabId, rect);
      return;
    }
    const sizes =
      edit?.id === next.id && same(edit.from, next.ratios)
        ? edit.ratios
        : next.ratios;
    const [start, span] =
      next.dir === "row"
        ? (["left", "width"] as const)
        : (["top", "height"] as const);
    let edge = rect[start];
    next.children.forEach((child, index) => {
      if (index)
        dividers.push({
          split: next,
          index,
          parent: rect,
          line: { ...rect, [start]: edge, [span]: 0 },
        });
      const length = rect[span] * sizes[index];
      visit(child, { ...rect, [start]: edge, [span]: length });
      edge += length;
    });
  }
  visit(node, FULL);
  return { cards, rects, dividers };
}

/** The cards of the main tab that holds `id`; on a phone one card with all its tabs. */
export function mainTabCards(
  groups: readonly TabGroup[] | undefined,
  id: number,
  phone: boolean,
): WorkspaceLayout {
  const own = groups?.find((group) => group.tabs.includes(id));
  return (
    (!phone && own?.layout) || {
      kind: "card",
      tabs: own?.tabs ?? [id],
      activeTabId: id,
    }
  );
}

export function cardStyle({ left, top, width, height }: Rect) {
  return {
    left: `${left}%`,
    top: `${top}%`,
    right: `${100 - left - width}%`,
    bottom: `${100 - top - height}%`,
  };
}

/** The half of a card a dragged tab would take, or "center" to join it. */
export function dropEdge(box: DOMRect, x: number, y: number): Edge | "center" {
  const across = (x - box.left) / box.width;
  const down = (y - box.top) / box.height;
  const [distance, edge] = (
    [
      [across, "left"],
      [1 - across, "right"],
      [down, "up"],
      [1 - down, "down"],
    ] as [number, Edge][]
  ).reduce((a, b) => (b[0] < a[0] ? b : a));
  return distance < 0.25 ? edge : "center";
}

export function createCardLayout(
  tree: () => WorkspaceLayout | undefined,
  active: () => number | undefined,
) {
  const [edit, setEdit] = createSignal<SizeEdit>();
  /** A tab of the maximized card. */
  const [max, setMax] = createSignal<number>();
  /** The tabs of the maximized card while it joins its neighbour. */
  const [joining, setJoining] = createSignal<readonly number[]>();
  const layout = createMemo(() => {
    const node = tree();
    return node && projectCards(node, edit());
  });
  const many = () => (layout()?.cards.length ?? 0) > 1;
  const cardOf = (id: number | undefined) =>
    layout()?.cards.find((card) => id !== undefined && card.tabs.includes(id));
  // On a page the focus follows a moment after the button, so the card waits for it.
  const maximized = () => {
    const card = many() ? cardOf(max()) : undefined;
    const own = joining();
    // Ends together with the join, not a frame before or after it.
    if (own && card?.tabs.some((id) => !own.includes(id))) return false;
    return !!card?.tabs.includes(active() ?? -1);
  };
  // Going to a tab of another card shows it where it is. Closing a tab of the
  // maximized card does not.
  createEffect(
    () => ({
      id: max(),
      on: maximized(),
      many: many(),
      now: active(),
      tabs: cardOf(active())?.tabs.slice() ?? [],
      joined: joining() !== undefined,
    }),
    ({ id, on, many, now, tabs, joined }, before) => {
      if (id === undefined || on || !before) return;
      if (joined) setJoining(undefined);
      if (!joined && many && before.on && tabs.some((tab) => before.tabs.includes(tab)))
        setMax(now);
      else if (before.on || before.now !== now) setMax(undefined);
    },
  );
  const rect = (id: number) =>
    maximized()
      ? id === active()
        ? FULL
        : undefined
      : layout()?.rects.get(id);
  /** Runs a join of the card of `id`, which ends the maximize when it is done. */
  const join = async (id: number, run: () => Promise<boolean>) => {
    if (maximized()) setJoining(cardOf(id)?.tabs.slice());
    const ok = await run();
    if (!ok) setJoining(undefined);
    return ok;
  };
  return { layout, many, cardOf, maximized, setMax, setEdit, rect, join };
}
export type CardModel = ReturnType<typeof createCardLayout>;
