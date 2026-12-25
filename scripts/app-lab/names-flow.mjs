import { check, fail } from "./agents-tasks-helpers.mjs";

export async function namesFlow(run) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const noId = async (when) => {
    for (const [name, page] of pages) {
      const found = await page.evaluate(() => [...document.querySelectorAll("*")].flatMap((e) =>
        [e.getAttribute("aria-label"), e.getAttribute("title"), ...(e.matches("script, style") ? [] :
          [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data))])
        .filter((text) => text?.includes("custom-")));
      check(`${when}: no id in ${name}`, found.length === 0, found.slice(0, 2).join(" | "));
    }
  };
  const panel = await run.openPanel(wide);
  await panel.getByLabel("Coordinator agent").click();
  await wide.getByRole("option", { name: "Codex", exact: true }).waitFor();
  const agents = (await wide.getByRole("option").allInnerTexts()).map((text) => text.trim());
  check("the coordinator list has the label", agents.includes("Command Code"), agents.join(", "));
  await wide.getByRole("option", { name: "Codex", exact: true }).click();
  await noId("before the start");
  await run.shot("names-1-start");
  await panel.getByRole("button", { name: "Start", exact: true }).click();
  const asked = await run.waitEvent("the worker was proposed", (e) => e.event === "proposed" && e.label === "names", 40_000);
  check("the start text has the short name", asked.names.at(-1) === "command-code", asked.names.join(", "));
  check("an unknown name is answered with the names", /unknown_agent/.test(asked.wrong) && asked.wrong.includes(asked.names.join(", ")), asked.wrong);
  check("the short name is accepted", asked.ok, asked.reason ?? "");
  await run.openPanel(narrow);
  for (const [name, page] of pages) {
    const bar = page.getByRole("region", { name: "Approval", exact: true });
    await run.wait(`${name}: the bar shows the label`, 10_000, async () => (await bar.innerText()).includes("Command Code"));
    check(`${name}: the bar shows the label`, true);
  }
  await noId("while it asks");
  await run.shot("names-2-approval");
  const approval = await run.approveIn(wide);
  if (approval.error) fail(`approval refused: ${approval.error}`);
  await run.waitEvent("the custom agent started and reported", (e) => e.event === "reported" && e.role === "worker", 30_000);
  run.open("look");
  const seen = await run.waitEvent("the coordinator looked", (e) => e.event === "look" && e.label === "names");
  check("agent_list and agent_status have the short name", seen.agents?.[0]?.provider === "command-code" && seen.status?.provider === "command-code", JSON.stringify(seen.status));
  check("nothing the coordinator read has an id", !JSON.stringify([asked, seen]).includes("custom-"));
  for (const [name, page] of pages) {
    await run.wait(`${name}: the task shows the label`, 10_000, async () => (await run.panel(page).innerText()).includes("Command Code"));
    check(`${name}: the task shows the label`, true);
  }
  await noId("while it runs");
  await run.shot("names-3-running");
  for (const [name, page] of pages) {
    const list = page.getByRole("region", { name: "Workspace agents", exact: true });
    const view = page.locator("button[aria-label=Agents][aria-pressed]").filter({ visible: true });
    if (!(await view.count())) await page.getByRole("button", { name: "Toggle sidebar", exact: true }).first().click();
    await view.first().click();
    const row = list.locator('button[data-child="true"]');
    await run.wait(`${name}: the sidebar row shows the label`, 10_000, async () => {
      const text = await row.getAttribute("aria-label");
      if (text.includes("Command Code")) return true;
      throw new Error(text);
    });
    const text = (await list.innerText()).replace(/\s+/g, " ");
    check(`${name}: the sidebar shows the label and no unknown state`, !/unknown|→/.test(text), text);
  }
  await noId("in the sidebar");
  await run.shot("names-4-sidebar");
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
