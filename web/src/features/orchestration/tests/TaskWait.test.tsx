// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it } from "vitest";
import { TaskWait } from "../TaskWait";
import type { WorkerSession } from "../WorkerPanel";

afterEach(cleanup);
type Wake = Parameters<typeof TaskWait>[0]["wake"];
const task = { id: 5, title: "Order", status: "waiting", revision: 3, note: "The shop confirms the order" };
const due = Date.now() / 1000 + 86400;
const hint = { task: 5, revision: 3, reason: "", due, told: null, byOwner: false, checkBack: true, byCoordinator: true };
const on = { enabled: false, paused: null, follow: { enabled: true, asked: [], pending: [] } };

async function shown(change: object, wake: object = {}, session: object = {}) {
  const source = {
    catalog: () => ({ tasks: [{ ...task, ...change }, { ...task, id: 6, status: "in_progress" }], finished: [] }),
    runs: () => [],
    ...session,
  } as unknown as WorkerSession;
  render(() => <TaskWait session={source} wake={wake as Wake} />);
  fireEvent.click(screen.getByRole("button", { name: "1 waiting task" }));
  return (await screen.findByRole("listitem")).textContent;
}

it("says what the task waits for and that nothing reports it", async () => {
  const text = await shown({});
  expect(text).toContain("#5 Order");
  expect(text).toContain("The shop confirms the order");
  expect(text).toContain("Nothing reports this to Tyller.");
  expect(text).toContain("No worker.");
  expect(screen.getAllByRole("button")).toHaveLength(1);
});

it.each([
  ["a check", { ...on, reminders: [hint] }, /The Coordinator checks it .*\d:\d\d.*\.$/],
  ["a named check", { ...on, reminders: [{ ...hint, reason: "CI is green" }] }, /The Coordinator checks it .*\d:\d\d.*: CI is green\./],
  ["a check at a limit", { ...on, enabled: true, paused: "Hourly limit reached", reminders: [hint] }, /The Coordinator checks it .*\d:\d\d/],
  ["a check without automatic work", { reminders: [hint] }, /Automatic work is off, so Tyller asks you .*\d:\d\d/],
  ["a check that runs", { ...on, reminders: [{ ...hint, told: 9 }] }, /The Coordinator checks it now/],
  ["a hint for the owner", { reminders: [{ ...hint, byCoordinator: false }] }, /Tyller asks you to check it .*\d:\d\d/],
  ["a told hint", { reminders: [{ ...hint, byCoordinator: false, told: 9, reason: "No change" }] }, /Check it by hand now/],
  ["a reminder beside a check", { ...on, reminders: [{ ...hint, checkBack: false }, hint] }, /The Coordinator checks it .* Tyller reminds you /],
  ["a reminder", { reminders: [{ ...hint, checkBack: false }] }, /Tyller reminds you .*\d:\d\d/],
  ["an open request", { follow: { asked: [{ task: 5, state: "read" }], pending: [] } }, /answer from its worker/],
  ["a review", { follow: { asked: [], pending: [{ task: 5, waiting: true }] } }, /Coordinator reviews it next/],
  ["a held review", { follow: { asked: [], pending: [{ task: 5, waiting: true, reason: "Hourly limit reached, it goes on in about 5 min" }] } }, /reviews it by itself\. Hourly limit reached, it goes on in about 5 min\./],
  ["a silent worker", { ...on, follow: { enabled: true, asked: [{ task: 5, state: "read", late: true }], pending: [] }, reminders: [{ ...hint, told: 9 }] }, /The Coordinator checks it now/],
])("names what ends the wait: %s", async (_, wake, line) => {
  expect(await shown({}, wake)).toMatch(line);
});

it("keeps an unknown worker unknown and names all linked pull requests", async () => {
  const links = ["https://github.com/o/r/pull/9", "https://github.com/o/r/pull/12"];
  const pulls = [{ task: 5, link: links[1], number: 12, state: "draft", head: "a", checks: null, at: 1 }];
  const text = await shown({ runs: ["gone"], links }, { pulls });
  expect(text).toContain("Last worker unknown.");
  expect(text).toContain("Pull request #9: not read yet.");
  expect(text).toContain("Pull request #12: draft when last read.");
  cleanup();
  // A reading of an older link says nothing about the newest one.
  const old = await shown({ links }, { pulls: [{ ...pulls[0], link: links[0], number: 9 }] });
  expect(old).toContain("Pull request #12: not read yet.");
});
