// @vitest-environment jsdom
import { choose } from "@/ui/tests/choose";
import { cleanup, fireEvent, render, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createBoardRequests } from "../boardRequests";
import CleanupDialog from "../CleanupDialog";
import { space } from "./fixtures";

const save = vi.hoisted(() => vi.fn(async (_text: string, name: string, _type: string) => name));
vi.mock("@/lib/saveText", () => ({ saveText: save }));

const counts: Record<string, number> = {};
const send = vi.fn();
beforeEach(() => {
  Object.assign(counts, { a: 12, b: 2, c: 0 });
  save.mockClear();
  send.mockReset();
  send.mockImplementation(async ({ kind, spaceId, age, on }) => {
    if (kind === "previewCleanup")
      return { count: counts[spaceId], until: 1000 + age, digest: `${spaceId}${age}`, auto: true };
    if (kind === "setCleanup") return { auto: on };
    if (kind === "exportTasks")
      return { tasks: [{ id: 1, title: `Of ${spaceId}`, note: "", status: "done", createdAt: 0, updatedAt: 0 }] };
    const removed = counts[spaceId];
    counts[spaceId] = 0;
    return { removed };
  });
});
afterEach(() => {
  cleanup();
  document.body.replaceChildren();
});

const open = () =>
  render(() => (
    <CleanupDialog
      spaces={[space("a", "Alpha"), space("b", "Beta"), space("c", "Gamma")]}
      leftOut={["Read only"]}
      requests={createBoardRequests(send)}
      close={() => {}}
    />
  ));
const sent = (kind: string) =>
  send.mock.calls.map(([request]) => request).filter((request) => request.kind === kind);
const item = (name: string) =>
  within(screen.getByRole("list", { name: "Spaces" }))
    .getAllByRole("listitem")
    .find((row) => row.textContent?.includes(name)) as HTMLElement;

/** The button, once every Space is counted. */
async function ready(name: string) {
  const button = (await screen.findByRole("button", { name })) as HTMLButtonElement;
  await vi.waitFor(() => expect(button.disabled).toBe(false));
  return button;
}

it("counts per Space, saves exactly that selection and removes it on the button", async () => {
  open();
  await ready("Remove 14 tasks");
  expect(item("Alpha").textContent).toContain("12 tasks");
  expect(item("Gamma").textContent).toContain("Nothing to remove");
  expect(screen.getByText(/Left out.*Read only/)).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Export first" }));
  await screen.findByText(/^Saved 2 tasks to /);
  expect(sent("exportTasks").map((r) => [r.spaceId, r.closedUntil])).toEqual([["a", 1090], ["b", 1090]]);
  expect(sent("applyCleanup")).toEqual([]);

  fireEvent.click(screen.getByRole("button", { name: "Remove 14 tasks" }));
  await vi.waitFor(() => expect(item("Beta").textContent).toContain("Removed 2 tasks"));
  expect(sent("applyCleanup").map((r) => [r.spaceId, r.until, r.digest])).toEqual([
    ["a", 1090, "a90"], ["b", 1090, "b90"],
  ]);
  await vi.waitFor(() =>
    expect((screen.getByRole("button", { name: "Remove" }) as HTMLButtonElement).disabled).toBe(true),
  );
});

it("counts again for another age and drops the answers for the earlier one", async () => {
  open();
  await ready("Remove 14 tasks");
  counts.a = 40;
  await choose(screen.getByRole("button", { name: /^Finished/ }), "At any time");
  await ready("Remove 42 tasks");
  fireEvent.click(screen.getByRole("button", { name: "Remove 42 tasks" }));
  await vi.waitFor(() => expect(sent("applyCleanup")[0]).toMatchObject({ until: 1000, digest: "a0" }));
});

it("removes nothing in a Space that changed, counts it again and goes on with the next", async () => {
  open();
  const button = await ready("Remove 14 tasks");
  const answer = send.getMockImplementation() as (request: object) => Promise<unknown>;
  send.mockImplementation(async (request) => {
    if (request.kind === "applyCleanup" && request.spaceId === "a") {
      counts.a = 11;
      throw { code: "forbidden", message: "The tasks changed meanwhile. Check the new number and try again." };
    }
    return answer(request);
  });
  fireEvent.click(button);
  await vi.waitFor(() => expect(item("Beta").textContent).toContain("Removed 2 tasks"));
  expect(item("Alpha").textContent).toContain("11 tasks");
  expect(within(item("Alpha")).getByRole("alert").textContent).toContain("changed meanwhile");
  await ready("Remove 11 tasks");
});

it("uses the whole touch label for its own automatic cleanup switch", async () => {
  open();
  await ready("Remove 14 tasks");
  const toggle = within(item("Beta")).getByRole("switch");
  const label = toggle.closest("label");
  expect(label?.control).toBe(toggle);
  expect(label?.classList.contains("pointer-coarse:min-h-11")).toBe(true);
  expect(label?.classList.contains("pointer-coarse:relative")).toBe(true);
  expect(
    toggle.parentElement?.classList.contains("pointer-coarse:static"),
  ).toBe(true);
  expect(
    toggle.parentElement?.classList.contains(
      "pointer-coarse:[&>input]:size-full",
    ),
  ).toBe(true);
  if (!label) throw new Error("Missing automatic cleanup label");
  fireEvent.click(label);
  await vi.waitFor(() =>
    expect(sent("setCleanup")).toMatchObject([{ spaceId: "b", on: false }]),
  );
  expect(sent("applyCleanup")).toEqual([]);
});

it("turns the automatic cleanup of one Space off", async () => {
  open();
  await ready("Remove 14 tasks");
  const toggle = within(item("Beta")).getByRole("switch") as HTMLInputElement;
  expect(toggle.checked).toBe(true);
  fireEvent.click(toggle);
  await vi.waitFor(() => expect(sent("setCleanup")).toMatchObject([{ spaceId: "b", on: false }]));
  await vi.waitFor(() =>
    expect((within(item("Beta")).getByRole("switch") as HTMLInputElement).checked).toBe(false),
  );
  expect((within(item("Alpha")).getByRole("switch") as HTMLInputElement).checked).toBe(true);
});
