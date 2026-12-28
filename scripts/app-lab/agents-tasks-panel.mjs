import fs from "node:fs";
import path from "node:path";
import { check, note, openTasks, startFixture } from "./lab-common.mjs";

export const panelMethods = {
  panel(page) {
    return page.getByRole("complementary", { name: "Tasks", exact: true });
  },

  openPanel: openTasks,
  startFixture,

  /** Chooses in a dropdown of the panel; its list opens outside the panel. */
  async choose(page, label, option) {
    await this.panel(page).getByLabel(label).click();
    await page.getByRole("option", { name: option, exact: true }).click();
  },

  async status(page, id) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    if (!(await row.count())) return null;
    const button = row.locator('button[aria-label^="Status:"]');
    if (await button.count()) {
      // A row that moves to another group is gone for a moment: the caller reads again.
      const label = await button.first().getAttribute("aria-label", { timeout: 1000 }).catch(() => null);
      if (label === null) return null;
      const match = /^Status: ([^.]+)\./.exec(label ?? "");
      return match ? match[1] : label;
    }
    return null;
  },

  async noteText(page, id) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    if (!(await row.count())) return null;
    const note = row.locator("[data-task-note]");
    return (await note.count()) ? (await note.first().innerText()).trim() : "";
  },

  async groupLabel(page, id) {
    return await this.panel(page).evaluate((root, taskId) => {
      const row = root.querySelector(`article[data-task-id="${taskId}"]`);
      if (!row) return null;
      let label = null;
      for (const child of row.parentElement.children) {
        if (child === row) break;
        if (child.tagName === "H3") label = child.querySelector("span")?.textContent?.trim() ?? child.textContent.trim();
      }
      return label;
    }, id);
  },

  async openClosed(page) {
    const panel = this.panel(page);
    const header = panel.locator("h3", { hasText: "Finished" });
    if (!(await header.count())) return;
    const show = header.getByRole("button", { name: "Show", exact: true });
    if (await show.count() && await show.isVisible().catch(() => false)) await show.click();
  },

  /** Shows the main tab that holds a worker's sub tab; false when none does. */
  async showWorker(page, name) {
    const sub = page.getByRole("tablist", { name: "Workspace tabs" }).getByRole("tab", { name: new RegExp(name) }).filter({ visible: true });
    if (await sub.count()) return true;
    for (const main of await page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab").filter({ visible: true }).all()) {
      await main.click();
      if (await sub.first().waitFor({ timeout: 700 }).then(() => true, () => false)) return true;
    }
    return false;
  },

  /** Opens the reported file of a task from another tab and expects its text. */
  async openFile(page, id, step) {
    const row = this.panel(page).locator(`article[data-task-id="${id}"]`);
    const head = row.locator("button[aria-expanded]").filter({ has: page.locator("[data-task-title]") });
    if (await head.count() && (await head.getAttribute("aria-expanded")) !== "true") await head.click();
    const text = page.locator(".cm-content", { hasText: "CSV rows: 3" }).filter({ visible: true });
    // The file opens beside the shell, in the same main tab: go to the shell in its row.
    await page.getByRole("tablist", { name: "Main tabs" }).getByRole("tab", { name: "home" }).click();
    await page.getByRole("tablist", { name: "Workspace tabs" }).getByRole("tab", { name: "home" }).filter({ visible: true }).first().click();
    await text.waitFor({ state: "hidden", timeout: 5000 });
    await row.getByRole("button", { name: "Open file", exact: true }).click();
    await text.waitFor({ timeout: 8000 });
    check(`${step}: Open file shows the reported file`, true);
    if (await head.count()) await head.click();
  },

  async agentCount(page) {
    const text = await page.getByRole("button", { name: /^Open Coordinator/ }).first().textContent().catch(() => "");
    const match = /(\d+) decisions? waiting/.exec(text ?? "");
    return match ? Number(match[1]) : 0;
  },

  /** Fails when something covers the bar's button: a person must reach it. */
  async reachable(page, name, step) {
    const button = name === "Open tab"
      ? page.getByRole("button", { name, exact: true }).last()
      : page.getByRole("region", { name: "Approval", exact: true })
        .getByRole("button", { name: name === "Approve 1" ? /^(Approve 1|Start worker)$/ : name, exact: true });
    const what = `${step}: ${name} is not covered`;
    await this.wait(what, 5_000, async () => {
      const hit = await button.evaluate((el) => {
        const box = el.getBoundingClientRect();
        const top = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
        return { ok: !!top && el.contains(top), top: top?.closest("[aria-label]")?.getAttribute("aria-label") ?? top?.tagName };
      }, undefined, { timeout: 1000 });
      if (!hit.ok) throw new Error(`covered by ${hit.top}`);
      return true;
    });
    check(what, true);
  },

  /** A real click, with the panel left open. */
  async approveIn(page) {
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await bar.getByRole("button", { name: /^(Approve 1|Start worker)$/ }).click();
    const outcome = await this.wait("approving the worker", 10_000, async () => {
      const alert = bar.getByRole("alert");
      if (await alert.count() && await alert.first().isVisible().catch(() => false)) {
        return { error: (await alert.first().innerText()).trim() };
      }
      if (!(await bar.isVisible().catch(() => false))) return { ok: true };
      const text = (await bar.innerText().catch(() => "")).replace(/\s+/g, " ");
      if (!/wants \d+ workers?|Start worker|Start \d+ workers/.test(text)) return { ok: true };
      return null;
    });
    return outcome;
  },

  async shot(step, { wide, narrow } = this) {
    fs.mkdirSync(this.options.out, { recursive: true });
    await wide.screenshot({ path: path.join(this.options.out, `wide-${step}.png`) });
    await narrow.screenshot({ path: path.join(this.options.out, `narrow-${step}.png`) });
    note(`pictures for step ${step} in ${this.options.out}`);
  }
};
