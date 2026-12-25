import type { WorkspaceLayout } from "@/core/commands";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { createCardLayout, dropEdge, mainTabCards, projectCards } from "../cardLayout";
import { WorkspaceCards } from "../WorkspaceCards";

afterEach(cleanup);
const card = (...tabs: number[]): WorkspaceLayout => ({ kind: "card", tabs, activeTabId: tabs[0] });
const split = (id: number, dir: "row" | "col", ratios: number[], ...children: WorkspaceLayout[]): WorkspaceLayout => ({ kind: "split", id, dir, ratios, children });
const four = split(1, "row", [0.6, 0.4], split(2, "col", [0.5, 0.5], card(1, 5), card(2)), split(3, "col", [0.25, 0.75], card(3), card(4)));

it("gives every card its place and every split its dividers", () => {
  const { cards, rects, dividers } = projectCards(four);
  expect(cards.map((c) => c.activeTabId)).toEqual([1, 2, 3, 4]);
  expect(rects.get(2)).toEqual({ left: 0, top: 50, width: 60, height: 50 });
  expect(rects.get(4)).toEqual({ left: 60, top: 25, width: 40, height: 75 });
  expect(rects.has(5)).toBe(false);
  expect(dividers.map((d) => [d.split.id, d.line])).toEqual([
    [2, { left: 0, top: 50, width: 60, height: 0 }],
    [1, { left: 60, top: 0, width: 0, height: 100 }],
    [3, { left: 60, top: 25, width: 40, height: 0 }],
  ]);
});

it("shows dragged sizes only until the host sends new ones", () => {
  const edit = { id: 1, from: [0.6, 0.4], ratios: [0.3, 0.7] };
  expect(projectCards(four, edit).rects.get(1)?.width).toBe(30);
  const later = split(1, "row", [0.5, 0.5], card(1), card(2));
  expect(projectCards(later, edit).rects.get(1)?.width).toBe(50);
});

it("reads the drop place from the nearest edge", () => {
  const box = new DOMRect(100, 100, 400, 200);
  expect(dropEdge(box, 110, 200)).toBe("left");
  expect(dropEdge(box, 490, 200)).toBe("right");
  expect(dropEdge(box, 300, 105)).toBe("up");
  expect(dropEdge(box, 300, 295)).toBe("down");
  expect(dropEdge(box, 300, 200)).toBe("center");
});

function setup(tree: WorkspaceLayout) {
  const [layout, setLayout] = createSignal<WorkspaceLayout>(tree);
  const [active, setActive] = createSignal(1);
  const resize = vi.fn(async () => true);
  const divide = vi.fn();
  let model!: ReturnType<typeof createCardLayout>;
  const view = render(() => {
    model = createCardLayout(layout, active);
    return (
      <WorkspaceCards model={model} active={active()} focus={setActive} split={divide} resize={resize}>
        {(item) => <span>{item().tabs.join(",")}</span>}
      </WorkspaceCards>
    );
  });
  const shown = () => [...view.container.querySelectorAll<HTMLElement>("[data-card]")].filter((e) => !e.hidden).map((e) => Number(e.dataset.card));
  return { model, setLayout, setActive, resize, divide, shown, view };
}

it("maximizes the card in use and restores when the focus goes to another", () => {
  const { model, setActive, shown, view } = setup(four);
  expect(shown()).toEqual([1, 2, 3, 4]);
  expect(view.container.querySelectorAll("[data-current]")).toHaveLength(1);
  fireEvent.click(screen.getAllByRole("button", { name: "Maximize pane" })[1]);
  flush();
  expect(shown()).toEqual([2]);
  expect(model.rect(1)).toBeUndefined();
  expect(screen.queryByRole("separator")).toBeNull();
  setActive(3);
  flush();
  expect(shown()).toEqual([1, 2, 3, 4]);
});

it("waits for the focus of a card that was not in use, and stays when a tab of it closes", () => {
  const [tree, setTree] = createSignal<WorkspaceLayout>(split(1, "row", [0.5, 0.5], card(1), card(2, 6)));
  const [active, setActive] = createSignal(1);
  let model!: ReturnType<typeof createCardLayout>;
  render(() => { model = createCardLayout(tree, active); return null; });
  flush();
  // As on a page: the button first, the tab in front later.
  model.setMax(2);
  flush();
  expect(model.maximized()).toBe(false);
  setActive(2);
  flush();
  expect(model.maximized()).toBe(true);
  setTree(split(1, "row", [0.5, 0.5], card(1), card(6)));
  setActive(6);
  flush();
  expect(model.maximized()).toBe(true);
  setActive(1);
  flush();
  setActive(6);
  flush();
  expect(model.maximized()).toBe(false);
});

it("ends the maximize in the same step as a join, and keeps it when that fails", async () => {
  const [tree, setTree] = createSignal<WorkspaceLayout>(
    split(1, "row", [0.4, 0.3, 0.3], card(1), card(2), card(3)),
  );
  let model!: ReturnType<typeof createCardLayout>;
  render(() => { model = createCardLayout(tree, () => 2); return null; });
  model.setMax(2);
  flush();
  await model.join(2, async () => false);
  flush();
  expect(model.maximized()).toBe(true);
  const done = model.join(2, async () => true);
  flush();
  expect(model.maximized()).toBe(true);
  setTree(split(1, "row", [0.7, 0.3], { kind: "card", tabs: [1, 2], activeTabId: 2 }, card(3)));
  flush();
  expect(model.maximized()).toBe(false);
  await done;
  flush();
  expect(model.maximized()).toBe(false);
  model.setMax(2);
  flush();
  expect(model.maximized()).toBe(true);
});

it("keeps the row of a single card, with split buttons and nothing to maximize", () => {
  const { setLayout, shown, view, divide } = setup(four);
  expect(view.container.querySelectorAll(".card-header")).toHaveLength(4);
  // Four cards are the most: only maximize is left.
  expect(screen.queryByRole("button", { name: /^Split/ })).toBeNull();
  setLayout(card(1));
  flush();
  expect(view.container.querySelectorAll(".card-header")).toHaveLength(1);
  expect(shown()).toEqual([1]);
  expect(view.container.querySelector("[data-current], [data-idle]")).toBeNull();
  expect(screen.queryByRole("button", { name: "Maximize pane" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Split right" }));
  fireEvent.click(screen.getByRole("button", { name: "Split down" }));
  expect(divide.mock.calls).toEqual([[1, "right"], [1, "down"]]);
});

it("maximizes and restores with a double-click on the empty part of the row only", () => {
  const [tree, setTree] = createSignal<WorkspaceLayout>(split(1, "row", [0.5, 0.5], card(1), card(2)));
  let model!: ReturnType<typeof createCardLayout>;
  const [active, setActive] = createSignal(1);
  const { container } = render(() => {
    model = createCardLayout(tree, active);
    return (
      <WorkspaceCards model={model} active={active()} focus={setActive} resize={async () => true}>
        {() => <div data-tab-id="1"><i>Tab</i></div>}
      </WorkspaceCards>
    );
  });
  flush();
  const row = (i: number) => container.querySelectorAll(".card-header")[i];
  const double = (at: Element) => { fireEvent.dblClick(at); flush(); };
  double(row(1).querySelector("i")!);
  double(screen.getAllByRole("button", { name: "Maximize pane" })[1]);
  expect(model.maximized()).toBe(false);
  double(row(1));
  expect([model.maximized(), active()]).toEqual([true, 2]);
  double(row(1));
  expect(model.maximized()).toBe(false);
  setTree(card(1));
  flush();
  double(row(0));
  expect(model.maximized()).toBe(false);
});

it("splits the card whose button is pressed", () => {
  const { divide } = setup(split(1, "row", [0.5, 0.5], card(1), card(2)));
  fireEvent.click(screen.getAllByRole("button", { name: "Split down" })[1]);
  expect(divide.mock.calls).toEqual([[2, "down"]]);
});

it("shows the main tab in front, as one card on a phone", () => {
  const groups = [
    { tabs: [1, 5, 2, 3, 4], activeTabId: 1, layout: four },
    { tabs: [6, 7], activeTabId: 6 },
  ];
  expect(mainTabCards(groups, 1, false)).toBe(four);
  expect(mainTabCards(groups, 5, true)).toEqual({ kind: "card", tabs: [1, 5, 2, 3, 4], activeTabId: 5 });
  expect(mainTabCards(groups, 7, false)).toEqual({ kind: "card", tabs: [6, 7], activeTabId: 7 });
  expect(mainTabCards(undefined, 9, false)).toEqual(card(9));
});

it("resizes by keyboard and resets with a double click", () => {
  const { resize } = setup(split(7, "row", [0.6, 0.4], card(1), card(2)));
  const handle = screen.getByRole("separator", { name: "Resize columns" });
  fireEvent.keyDown(handle, { key: "ArrowLeft" });
  const [id, ratios] = resize.mock.calls[0] as unknown as [number, number[]];
  expect(id).toBe(7);
  expect(ratios[0]).toBeCloseTo(0.55);
  fireEvent.dblClick(handle);
  expect(resize).toHaveBeenLastCalledWith(7, [0.5, 0.5]);
});
