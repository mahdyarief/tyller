// agents-tasks.mjs --case install (#559): the Install button of a missing agent.
// `npm` is a stand-in that only writes a small program into the lab's own
// folder. The PATH here has no /usr/bin, so no real npm or agent is found.

import fs from "node:fs";
import path from "node:path";

const TOOLS = ["bash", "sh", "env", "cat", "sleep", "chmod", "dirname", "uname", "id", "ls", "stty", "tput"];
const MISSING = ["kilo", "codex", "claude", "opencode", "freebuff-auth", "agy"];

/** The lab's PATH for this case, before the host starts. */
export function prepareInstall(run, fakebin) {
  const tools = path.join(run.home, "tools");
  fs.mkdirSync(tools);
  for (const name of TOOLS) fs.symlinkSync(path.join("/usr/bin", name), path.join(tools, name));
  for (const name of MISSING) fs.rmSync(path.join(fakebin, name), { force: true });
  fs.writeFileSync(path.join(run.home, ".bash_profile"), `export PATH="${fakebin}:${tools}"\n`);
  fs.writeFileSync(path.join(fakebin, "npm"), `#!/bin/bash
echo "$*" >>"${run.home}/npm.log"
echo "stand-in npm: $*"
sleep 3
if [ -e "${run.home}/npm-fails" ]; then echo "npm error code EACCES (stand-in)" >&2; exit 243; fi
case "$3" in
  @kilocode/cli) name=kilo ;; @openai/codex) name=codex ;; *) exit 1 ;;
esac
printf '#!/bin/sh\\necho stand-in\\n' >"${fakebin}/$name"
chmod 755 "${fakebin}/$name"
echo "added 1 package"
`, { mode: 0o755 });
  // Should a real npm ever be found, it cannot reach the network or the system.
  Object.assign(run.env, {
    npm_config_offline: "true",
    npm_config_registry: "http://127.0.0.1:9/",
    npm_config_prefix: path.join(run.home, "npm-prefix"),
  });
}

export async function installFlow(run, check) {
  const { wide, narrow } = run;
  const pages = [["wide", wide], ["narrow", narrow]];
  const log = () => fs.readFileSync(path.join(run.home, "npm.log"), "utf8").trim().split("\n");
  const row = (page, label) => page.locator("li").filter({ hasText: label }).filter({ visible: true }).first();
  const button = (page, label) => page.getByRole("button", { name: `Install ${label}`, exact: true });
  const openSettings = async (page) => {
    await page.evaluate(() => { location.hash = "#settings/cli-agents"; });
    await row(page, "Kilo Code").waitFor();
  };
  const tabs = (page) => page.getByRole("tab").count();
  const closeSettings = async (page) => {
    await page.evaluate(() => { location.hash = ""; });
    await row(page, "Kilo Code").waitFor({ state: "detached" });
  };

  // Settings lies over the tabs, which then have no role: count them before.
  const atStart = await tabs(wide);
  for (const [name, page] of pages) {
    await openSettings(page);
    await button(page, "Kilo Code").waitFor();
    check(`${name}: grok and antigravity are missing without a button`,
      (await row(page, "Grok").innerText()).includes("not found") && (await row(page, "Antigravity").innerText()).includes("not found")
      && !(await button(page, "Grok").count()) && !(await button(page, "Antigravity").count()));
    const seen = await button(page, "Kilo Code").evaluate((element) => ({
      title: element.title, size: getComputedStyle(element).fontSize, right: element.getBoundingClientRect().right,
      wide: document.documentElement.scrollWidth, view: innerWidth,
      over: [...element.closest("li").querySelectorAll("*")].some((part) => part.getBoundingClientRect().right > innerWidth),
    }));
    check(`${name}: the button names the exact command`, seen.title.endsWith("npm install -g @kilocode/cli"), seen.title);
    check(`${name}: small text and nothing wider than the screen`, ["11px", "12px"].includes(seen.size) && seen.wide <= seen.view && !seen.over, JSON.stringify(seen));
  }
  await run.shot("install-1-offered");

  const press = async (name, page, label) => {
    await button(page, label).click();
    await run.wait(`${name}: the row says it is installing`, 5000, async () => (await button(page, label).innerText()) === "Installing…");
    check(`${name}: the row says it is installing`, true);
  };

  fs.writeFileSync(path.join(run.home, "npm-fails"), "");
  await press("wide", wide, "Kilo Code");
  await run.wait("the row offers it again after a failure", 20_000, async () => (await button(wide, "Kilo Code").innerText()) === "Install");
  check("after a failure the row still says not found", (await row(wide, "Kilo Code").innerText()).includes("not found"));
  check("the fixed command ran once", log().join("|") === "install -g @kilocode/cli", log().join("|"));
  await closeSettings(wide);
  await run.wait("one more tab", 8000, async () => (await tabs(wide)) === atStart + 1);
  check("it ran in one new terminal tab", true);
  await new Promise((done) => setTimeout(done, 800));
  await run.shot("install-2-failed");
  fs.rmSync(path.join(run.home, "npm-fails"));

  await press("narrow", narrow, "Kilo Code");
  await run.shot("install-3-installing");
  await run.wait("narrow: the row is found without a restart", 20_000, async () => !(await row(narrow, "Kilo Code").innerText()).includes("not found"));
  check("narrow: the row is found without a restart", !(await button(narrow, "Kilo Code").count()));
  await run.shot("install-4-found");
  await closeSettings(narrow);
  await new Promise((done) => setTimeout(done, 800));
  await run.shot("install-5-tab");

  const launcher = async () => {
    await wide.getByRole("button", { name: "New tab", exact: true }).click();
    await wide.getByRole("menuitem", { name: "Launch terminal agent" }).click();
    await wide.getByRole("button", { name: "Codex", exact: true }).click();
  };
  await launcher();
  await button(wide, "Codex").waitFor();
  await run.shot("install-6-launcher");
  const before = await tabs(wide);
  await button(wide, "Codex").click();
  await run.wait("the launcher gives way to the new tab", 8000, async () => (await tabs(wide)) === before + 1);
  await launcher();
  await run.wait("the launcher finds it", 20_000, async () => !(await button(wide, "Codex").count()));
  check("the launcher finds it after the install", !(await wide.getByText(/Not found on PATH/).count()));
  check("each press ran one command", log().length === 3 && log()[2] === "install -g @openai/codex", log().join("|"));

  fs.rmSync(path.join(run.home, "fakebin", "npm"));
  for (const [name, page] of pages) {
    await page.reload();
    await run.waitAppReady(page, name);
    await openSettings(page);
    await row(page, "Claude").getByText("Node.js is needed", { exact: true }).waitFor();
    check(`${name}: without npm a line and no button`, !(await page.getByRole("button", { name: /^Install / }).count()));
    const over = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
    const cut = await page.evaluate(() => [...document.querySelectorAll("li .truncate")].filter((part) => part.clientWidth < 40 && part.scrollWidth > part.clientWidth).map((part) => part.textContent));
    check(`${name}: every name and command can be read`, !cut.length, cut.join(" | "));
    check(`${name}: still not wider than the screen`, !over);
  }
  await run.shot("install-7-no-npm");
  check("no page errors", run.pageErrors.length === 0, run.pageErrors.slice(0, 2).join(" | "));
}
