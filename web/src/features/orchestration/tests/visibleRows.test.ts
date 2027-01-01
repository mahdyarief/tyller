// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { observeRows } from "../visibleRows";

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

it("requires layout evidence and follows scroll clipping when intersection observation is absent", () => {
  vi.stubGlobal("IntersectionObserver", undefined);
  const list = document.createElement("div");
  list.style.overflowY = "auto";
  list.getBoundingClientRect = () => new DOMRect(0, 0, 180, 60);
  document.body.append(list);
  const row = document.createElement("button");
  list.append(row);
  const publish = vi.fn();
  const stop = observeRows([row], publish);
  expect(publish).toHaveBeenLastCalledWith([]);
  let y = 80;
  row.getBoundingClientRect = () => new DOMRect(0, y, 100, 40);
  list.dispatchEvent(new Event("scroll"));
  expect(publish).toHaveBeenLastCalledWith([]);
  y = 25;
  list.dispatchEvent(new Event("scroll"));
  expect(publish).toHaveBeenLastCalledWith([row]);
  list.hidden = true;
  window.dispatchEvent(new Event("resize"));
  expect(publish).toHaveBeenLastCalledWith([]);
  stop();
  list.dispatchEvent(new Event("scroll"));
  expect(publish).toHaveBeenCalledTimes(4);
});
