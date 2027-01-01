import fs from "node:fs";
import { dirname } from "node:path";

/** The Open task card the fixture adds for task #50, with its controls. */
export async function inspectTaskCard(page) {
  const card = page.locator(".agents-task-card").filter({ hasText: "Task #50" });
  if (!(await card.count())) return { missing: true };
  await card.first().scrollIntoViewIfNeeded();
  return card.first().evaluate((el) => {
    const box = (node) => {
      const r = node.getBoundingClientRect();
      return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height };
    };
    const pseudoAfter = (node) => {
      const cs = getComputedStyle(node, "::after");
      if (!cs || cs.content === "none" || cs.content === "normal") return null;
      const width = parseFloat(cs.width);
      const height = parseFloat(cs.height);
      if (!Number.isFinite(width) || !Number.isFinite(height)) return null;
      const er = node.getBoundingClientRect();
      const ec = getComputedStyle(node);
      const padLeft = er.left + parseFloat(ec.borderLeftWidth);
      const padTop = er.top + parseFloat(ec.borderTopWidth);
      const resolve = (value, size) =>
        String(value).endsWith("%") ? (parseFloat(value) / 100) * size : parseFloat(value);
      const m = new DOMMatrixReadOnly(cs.transform || "none");
      const left = padLeft + resolve(cs.left, node.clientWidth) + m.m41;
      const top = padTop + resolve(cs.top, node.clientHeight) + m.m42;
      return { left, top, right: left + width, bottom: top + height, width, height };
    };
    const target = (node) => {
      if (!node) return null;
      const r = box(node);
      const p = pseudoAfter(node);
      return { targetWidth: Math.max(r.width, p?.width ?? 0), targetHeight: Math.max(r.height, p?.height ?? 0), pseudo: !!p };
    };
    const hit = (node) => {
      if (!node) return null;
      const r = box(node);
      const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !!top && (top === node || node.contains(top));
    };
    const cs = getComputedStyle(el);
    const header = el.querySelector(":scope > div");
    const title = header?.querySelector(":scope > strong");
    const more = el.querySelector('button[aria-label^="More:"]');
    const step = el.querySelector("[data-step]");
    const phases = el.querySelector("[data-task-phases]");
    const evidence = el.querySelector("[data-task-evidence]");
    const meta = el.querySelector("[data-task-meta]");
    const pill = el.querySelector(".task-pill");
    const children = [...el.children]
      .map(box)
      .filter((r) => r.height > 0);
    const gaps = children.slice(1).map((r, i) => r.top - children[i].bottom);
    const lineHeight = (node) => parseFloat(getComputedStyle(node).lineHeight) || 0;
    const headerBox = header ? box(header) : null;
    const titleBox = title ? box(title) : null;
    return {
      missing: false,
      card: { ...box(el), clientWidth: el.clientWidth, scrollWidth: el.scrollWidth },
      rowGap: parseFloat(cs.rowGap),
      display: cs.display,
      flexDirection: cs.flexDirection,
      children: children.length,
      gaps,
      titleLines: title && titleBox && lineHeight(title) ? Math.round(titleBox.height / lineHeight(title)) : null,
      header: headerBox && {
        ...headerBox,
        inside: titleBox && pill && more
          ? titleBox.left >= el.getBoundingClientRect().left + 1 && titleBox.right <= el.getBoundingClientRect().right - 1
          : null,
      },
      pill: pill ? box(pill) : null,
      more: more
        ? { ...box(more), ...target(more), hit: hit(more), label: more.getAttribute("aria-label") }
        : null,
      step: step
        ? { ...box(step), ...target(step), hit: hit(step), marginBlock: getComputedStyle(step).marginBlock, text: step.textContent }
        : null,
      phases: phases ? { ...box(phases), text: phases.textContent } : null,
      evidence: evidence ? { ...box(evidence), text: evidence.textContent } : null,
      meta: meta ? { ...box(meta), text: meta.textContent } : null,
      overflowX: el.scrollWidth > el.clientWidth + 0.5,
      phaseNow: phases?.querySelector('[aria-current="step"]')?.textContent ?? null,
    };
  });
}

export async function inspectMenu(page, shotPath) {
  const card = page.locator(".agents-task-card").filter({ hasText: "Task #50" });
  const more = card.locator('button[aria-label^="More:"]');
  if (!(await more.count())) return null;
  await more.click();
  const menu = page.getByRole("menu");
  const opened = await menu.waitFor({ timeout: 3000 }).then(() => true, () => false);
  if (!opened) return { opened: false };
  const result = await menu.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const items = [...el.querySelectorAll('[role^="menuitem"]')].map((item) => {
      const b = item.getBoundingClientRect();
      return { text: item.textContent.trim().slice(0, 60), height: b.height, bottom: b.bottom, right: b.right };
    });
    return {
      opened: true,
      left: r.left, top: r.top, right: r.right, bottom: r.bottom,
      viewport: { width: innerWidth, height: innerHeight },
      items,
    };
  });
  if (shotPath) {
    fs.mkdirSync(dirname(shotPath), { recursive: true });
    await page.screenshot({ path: shotPath });
  }
  await page.keyboard.press("Escape");
  return result;
}
