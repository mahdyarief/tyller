// agents-tasks.mjs --case approval[-cli]: a worker proposal that waits for the
// person is on the page wherever they are, and the coordinator says so once.
// The coordinator has the MCP server, or with approval-cli only the CLI.
// approval-space: the coordinator is in a Space that a web page made for itself,
// and the person looks at Default, the desktop window's Space, where a task of
// its own already needs them.
// The second worker is Kilo Code, which starts as any built-in agent.
import fs from "node:fs";
import path from "node:path";
import { enableAgents } from "./lab-common.mjs";

export async function approvalFlow(run, check, { cli = false, own = false } = {}) {
  const { wide, narrow } = run;
  const second = () => run.workspaceFrames.findLast(frame => frame.label === "wide").spaces.find(space => space.id !== "default");
  if (!second()) {
    await wide.locator("button[aria-haspopup=dialog][data-state]:has(>span.truncate)").click();
    await wide.getByRole("button", { name: "New space", exact: true }).click();
    await run.wait("created a second Space", 15_000, async () => second());
    await run.alignWindows(wide, narrow);
  }
  const made = second();
  if (!made) throw new Error("there is no second Space");
  const [home, away] = own ? [made, { id: "default", name: "Default" }] : [{ id: "default", name: "Default" }, made];
  const named = `In Space ${home.name}`;
  const pages = [["wide", wide], ["narrow", narrow]];
  const bar = (page) => page.getByRole("region", { name: "Approval", exact: true });
  const asks = async (when, worker, { space, on = pages } = {}) => {
    for (const [name, page] of on) {
      const text = await run.wait(`${when}: ${name} asks for ${worker}`, 10_000, async () => {
        const seen = (await bar(page).innerText({ timeout: 1000 })).replace(/\s+/g, " ");
        return seen.includes(worker === "w2" ? "Kilo Code" : "OpenCode") && (space === undefined || seen.includes(named) === space) ? seen : null;
      });
      check(`${when}: ${name} asks for ${worker}`, text.includes("Decline") && /Approve 1|Start worker/.test(text), text);
      if (space !== undefined) check(`${when}: ${name} ${space ? "names the Space" : "does not name its own Space"}`, text.includes(named) === space, text);
      const box = await bar(page).getByRole("button", { name: /^(Approve 1|Start worker)$/ }).boundingBox();
      const { width, height } = page.viewportSize();
      check(`${when}: ${name} has Approve on the screen`, box && box.x >= 0 && box.x + box.width <= width && box.y + box.height <= height, JSON.stringify(box));
    }
  };
  const gone = async (when) => {
    for (const [name, page] of pages) {
      await run.wait(`${when}: ${name} asks no more`, 10_000, async () => !(await bar(page).isVisible()));
      check(`${when}: ${name} asks no more`, true);
    }
  };
  let n = 0;
  const propose = async () => {
    run.open(`ask-${++n}`);
    const mine = (event) => (e) => e.event === event && e.n === n;
    const asked = await run.waitEvent(`proposal ${n}`, mine("asked"));
    check(`proposal ${n} waits for the person`, asked.answer.status === "pending_review" && /tell them once to press Approve/.test(asked.answer.next), asked.answer.next);
    const waited = await run.waitEvent(`wait ${n}`, mine("waited"));
    check(`waiting says that a person must approve proposal ${n}, and where`, /^A person must approve a worker: tell them once to press Approve in the bar at the bottom/.test(waited.answer.next), waited.answer.next);
    return cli && n === 1 ? "opencode" : `w${n}`;
  };
  /** The Space that a page of its own opens, which is not the coordinator's. */
  const spaceOf = async (tag, name, page, id) => {
    const answer = await run.selectSpace(page, tag, id);
    if (answer.error) throw new Error(`${name}: ${answer.error}`);
  };

  if (own) {
    // Default has a task that needs the person, which is nothing for the bar.
    const first = await run.openPanel(wide);
    await run.startFixture(wide, "Claude");
    const mark = await run.waitEvent("Default's own task", (e) => e.event === "needs-you");
    check("Default has a task that needs the person", mark.ok, mark.reason);
    await first.getByText("Choose a colour", { exact: true }).waitFor();
    for (const [name, page] of pages) await spaceOf(name, name, page, home.id);
    // The page closes the panel on a move, a moment later than it shows the Space.
    await first.waitFor({ state: "hidden" });
    await enableAgents(wide, home.name);
  }
  const panel = await run.openPanel(wide);
  await run.startFixture(wide, cli ? "OpenCode" : "Codex");

  const one = await propose();
  if (cli) {
    const refused = await run.waitEvent("the refusal", (e) => e.event === "refused");
    check("a next task without a worker is answered with the command that proposes one", refused.code !== 0 && /agent spawn --tab opencode --provider opencode .*--request-id ap-1$/.test(refused.command) && /A person approves it/.test(refused.message), refused.message);
  }
  await asks("beside the open panel", one, { space: false });
  await run.shot("approval-1-same-space");
  await panel.getByRole("button", { name: "Close", exact: true }).click();
  await asks("with the panel closed", one);

  for (const [name, page] of pages) await spaceOf(name, name, page, away.id);
  await asks("in another Space", one, { space: true });
  await run.shot("approval-2-other-space");
  for (const [, page] of pages) await page.reload();
  for (const [name, page] of pages) await run.waitAppReady(page, name);
  await asks("after a reload", one);

  // Saving the coordinator's settings takes nothing off the page.
  const { stamp } = run.workspaceFrames.findLast((frame) => frame.label === "wide");
  const act = (action) => wide.evaluate((request) => globalThis.__TAURI_INTERNALS__.invoke("orchestration_workers", { request }), {
    spaceId: home.id, bootId: stamp.bootId, activationEpoch: 1, action,
  });
  const { team } = await act({ kind: "settings" });
  const saved = await act({ kind: "saveSettings", team });
  check("the settings were saved", saved.team.revision === team.revision + 1);
  await wide.waitForTimeout(1000);
  await asks("after saved settings", one);

  await bar(narrow).getByRole("button", { name: "Decline", exact: true }).click();
  await gone("after Decline");
  const two = await propose();
  await asks("the next proposal", two);
  const approval = await run.approveIn(narrow);
  check("the phone approves it", !approval.error, approval.error);
  await gone("after Approve");
  await run.wait("the worker's tab", 15_000, async () => {
    await spaceOf("wide", "wide", wide, home.id);
    return run.showWorker(wide, two);
  });
  check("the approved worker has its tab", true);
  await run.waitEvent("the kilo stand-in runs", (e) => e.agent === "kilo");
  const kilo = path.join(run.home, ".config/kilo");
  check("Kilo Code got its task with --prompt and the plugin that reports its state",
    fs.existsSync(path.join(kilo, "tyller-notifications/tui.js")) &&
      JSON.parse(fs.readFileSync(path.join(kilo, "tui.jsonc"), "utf8")).plugin[0] === "./tyller-notifications/tui.js");
  await run.shot("approval-3-kilo");
  const starts = run.events().filter((e) => e.event === "started");
  check("each start has its full-access option", starts.length > 1 && starts.every((e) => e.fullAccess), starts.map((e) => `${e.agent}=${e.fullAccess}`).join(","));
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
