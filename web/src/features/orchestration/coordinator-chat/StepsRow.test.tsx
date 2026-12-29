import type { ChatItem_Serialize, ChatRecord_Serialize, ReplyShape_Serialize } from "@/core/bindings";
import { writeClipboardText } from "@/core/textClipboard";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, For, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { record, reply } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({ useTopic: () => ({}), useStateStreamToken: () => () => "open" }));
vi.mock("@/core/textClipboard", () => ({ writeClipboardText: vi.fn(async () => {}) }));
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

type State = Extract<ChatItem_Serialize, { kind: "turn" }>["state"];
function event(seq: number, item: ChatItem_Serialize): ChatRecord_Serialize {
  return { ...record(seq, ""), timestampMs: seq * 1000, item };
}
const turn = (seq: number, state: State, reason: string | null = null) =>
  event(seq, { kind: "turn", state, reason });
function answer(seq: number, text: string, partial: boolean, shape?: ReplyShape_Serialize) {
  return event(seq, { kind: "assistant", batch: seq, text, partial, truncated: false, shape });
}

const parts = ["Checking the 🌴 files.", "Now the tests.", "**All good**, see [log](https://example.org/log)"];
const text = parts.join("\n\n");
const second = parts[0].length + 2;
const last = second + parts[1].length + 2;
const shape: ReplyShape_Serialize = {
  version: 1,
  total: 3,
  steps: [{ label: "Read", at: second }, { label: "Read", at: second }, { label: "Shell", at: last }],
  answer: { start: last, end: text.length },
};
const running = [turn(1, "running"), answer(3, `${parts[0]}\n\n${parts[1]}`, true)];
const settled = [turn(1, "running"), answer(12, text, false, shape), turn(13, "completed")];

function mount(initial: ChatRecord_Serialize[], activity?: string) {
  const [records, set] = createSignal(initial);
  const view = render(() => (
    <For each={rows(records())} keyed={(r) => r.seq}>
      {(row) => <HistoryRow row={row()} activity={row().state === "running" ? activity : undefined} />}
    </For>
  ));
  return { ...view, update: (next: ChatRecord_Serialize[]) => { set(next); flush(); } };
}
function disclosure(label = "3 steps") {
  const details = screen.getByText(label).closest("details");
  if (!details) throw Error("No disclosure");
  return details;
}
function toggle(details: HTMLDetailsElement, open = true) {
  details.open = open;
  fireEvent(details, new Event("toggle"));
  flush();
}

it("streams everything, then folds the work above the final answer", () => {
  const view = mount(running, "tool:Shell");
  expect(screen.getByRole("status").textContent).toContain("Run command…");
  expect(view.container.textContent).toContain(parts[0]);
  expect(view.container.textContent).toContain(parts[1]);
  view.update(settled);
  const details = disclosure();
  expect(details.open).toBe(false);
  expect(view.container.textContent).not.toContain(parts[1]);
  const final = screen.getByText("All good");
  expect(details.compareDocumentPosition(final) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  toggle(details);
  expect([...details.querySelectorAll("li")].map((li) => li.textContent)).toEqual([
    parts[0], "Read file ×2", parts[1], "Run command",
  ]);
  expect(details.textContent).not.toContain("All good");
});

it("shows the total time once", () => {
  const { container } = mount(settled);
  expect(disclosure().querySelector("summary")?.textContent).toBe("3 steps · 12s");
  expect(container.textContent?.match(/12s/g)).toHaveLength(1);
});

it("copies and links only the final answer", async () => {
  const { container } = mount(settled);
  toggle(disclosure());
  expect(container.querySelector("a")?.getAttribute("href")).toBe("https://example.org/log");
  fireEvent.click(screen.getByRole("button", { name: "Copy answer" }));
  await waitFor(() => expect(writeClipboardText).toHaveBeenCalledWith(parts[2]));
});

it("keeps a manual expansion when the reply settles and when it is read again", () => {
  const tool = event(2, { kind: "tool", name: "task_list", allowed: true, summary: "" });
  const view = mount([running[0], tool, running[1]]);
  const details = disclosure("1 step");
  toggle(details);
  view.update([settled[0], tool, ...settled.slice(1)]);
  expect(disclosure()).toBe(details);
  expect(details.open).toBe(true);
  expect(details.textContent).toContain(parts[1]);
  view.update([settled[0], tool, ...settled.slice(1)].map((r) => ({ ...r })));
  expect(details.open).toBe(true);
});

it("opens from the keyboard through a native summary", () => {
  mount(settled);
  const summary = disclosure().querySelector("summary");
  summary?.focus();
  expect(document.activeElement).toBe(summary);
  expect(summary?.tagName).toBe("SUMMARY");
});

it("takes how a call ended from the host record, and counts it once", () => {
  const steps = [{ label: "task_create", at: 0 }, { label: "task_create", at: 0 }, { label: "Read", at: 0 }];
  mount([
    turn(1, "running"),
    event(2, { kind: "effectStarted", operation: "task_create" }),
    event(3, { kind: "effectEnded", operation: "task_create", success: true }),
    event(4, { kind: "tool", name: "task_create", allowed: false, summary: "Not permitted" }),
    answer(5, "Done", false, { version: 1, total: 3, steps, answer: { start: 0, end: 4 } }),
    turn(6, "completed"),
  ]);
  toggle(disclosure());
  expect(disclosure().querySelector("ol")?.textContent).toBe("Created task› Create task› Read file");
  // The refusal stays outside the fold.
  expect(screen.getByText(/denied · Not permitted/).closest("details")).toBeNull();
});

it("says when a turn ended without an answer and keeps its earlier words", () => {
  const { container } = mount([
    turn(1, "running"),
    answer(5, parts[0], false, { version: 1, total: 1, steps: [{ label: "tool", at: parts[0].length }], answer: null }),
    turn(6, "completed"),
  ]);
  expect(screen.getByText("No final answer was returned.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Copy answer" })).toBeNull();
  expect(container.textContent).not.toContain(parts[0]);
  toggle(disclosure("1 step"));
  expect(disclosure("1 step").textContent).toContain(`${parts[0]}Use a tool`);
});

it("shows an empty reply of tools alone, but no missing answer for an automatic check", () => {
  const empty = [
    turn(1, "running"),
    answer(5, "", false, { version: 1, total: 1, steps: [{ label: "Read", at: 0 }], answer: null }),
    turn(6, "completed"),
  ];
  mount(empty);
  expect(screen.getByText("No final answer was returned.")).toBeTruthy();
  cleanup();
  mount(empty.map((r) => ({ ...r, source: "automatic" })));
  expect(screen.queryByText("No final answer was returned.")).toBeNull();
  expect(disclosure("1 step")).toBeTruthy();
});

it("keeps an automatic turn without a word to one line and its steps", () => {
  const user = event(1, { kind: "user", text: "Worker update · Review task #7", fingerprint: "" });
  const quiet = [
    user,
    turn(2, "running"),
    answer(5, "", false, { version: 1, total: 1, steps: [{ label: "task_update", at: 0 }], answer: null }),
    turn(6, "completed"),
  ].map((r) => ({ ...r, source: "automatic" }));
  const { container } = mount(quiet);
  expect(screen.getByText("Automatic turn · Review task #7")).toBeTruthy();
  expect(container.textContent).not.toMatch(/Coordinator|No final answer/);
  expect(disclosure("1 step")).toBeTruthy();
  cleanup();
  // A blocker it did write is a normal answer.
  mount([...quiet.slice(0, 2), { ...answer(5, "Sign in first.", false), source: "automatic" }, quiet[3]]);
  expect(screen.getByText("Coordinator")).toBeTruthy();
  expect(screen.getByText("Sign in first.")).toBeTruthy();
});

it("names a message of the owner that got no word, unless a question card answers it", () => {
  const user = event(1, { kind: "user", text: "Is it done?", fingerprint: "" });
  const end = event(4, { kind: "effectEnded", operation: "codex_turn", success: true });
  const silent = [user, turn(2, "running"), end, turn(5, "completed")];
  mount(silent);
  expect(screen.getByText("No final answer was returned.")).toBeTruthy();
  cleanup();
  const receipt = JSON.stringify({ task: 7, revision: 2, status: "needs_you", question: "Which one?" });
  const asked = { ...event(3, { kind: "effectEnded", operation: "ask_owner", success: true, receipt }), source: "tool" };
  const [row] = rows([user, turn(2, "running"), asked, end, turn(5, "completed")]);
  expect(row.unanswered).toBe(false);
});

it("never shows the permission marker, not even half written or cut off", () => {
  for (const written of ["May I?\n[[worker-per", "May I?\n[[worker-permission]]"]) {
    const { container } = mount([turn(1, "running"), answer(3, written, true)]);
    expect(container.textContent).not.toContain("[[");
    cleanup();
  }
  mount([turn(1, "running"), answer(3, "See [[notes", true)]);
  expect(screen.getByText(/See \[\[notes/)).toBeTruthy();
});

it("separates commentary from the answer without any tool", () => {
  mount([answer(5, "Thinking aloud\n\nYes", false, { version: 1, total: 0, steps: [], answer: { start: 16, end: 19 } }), turn(6, "completed")]);
  toggle(disclosure("Earlier updates"));
  expect(disclosure("Earlier updates").querySelector("ol")?.textContent).toBe("Thinking aloud");
  expect(screen.getByText("Yes")).toBeTruthy();
});

it("names the steps past the listed ones", () => {
  mount([answer(5, "Done", false, { version: 1, total: 70, steps: [{ label: "Read", at: 0 }], answer: { start: 0, end: 4 } }), turn(6, "completed")]);
  toggle(disclosure("70 steps"));
  expect(disclosure("70 steps").textContent).toContain("Read file› 69 more");
});

it("never splits a reply without valid metadata", () => {
  const broken: (ReplyShape_Serialize | undefined)[] = [
    undefined,
    { ...shape, version: 2 },
    { ...shape, total: 1 },
    { ...shape, answer: { start: last, end: text.length + 1 } },
    { ...shape, answer: { start: 9, end: 3 } },
    { ...shape, steps: [{ label: "Read", at: last }, { label: "Read", at: 2 }] },
    { ...shape, steps: [{ label: "Read", at: -1 }] },
    { ...shape, steps: [{ label: "Read", at: 1.5 }] },
  ];
  for (const bad of broken) {
    const { container } = mount([turn(1, "running"), answer(12, text, false, bad), turn(13, "completed")]);
    expect(container.querySelector("details")).toBeNull();
    expect(container.textContent).toContain(parts[0]);
    expect(container.textContent).toContain("All good");
    cleanup();
  }
  // Pieces of one long answer carry no usable offsets either.
  const [row] = rows([{ ...answer(2, "one ", false) }, { ...answer(3, "two", false, shape), item: { ...answer(2, "two", false, shape).item } }]);
  expect([row.answer?.join(""), row.shape]).toEqual(["one two", undefined]);
});

it.each([
  ["failed", "incomplete_reply", /stopped after a progress update/],
  ["cancelled", null, /Reply stopped/],
  ["uncertain", "engine_exit", /closed during this reply/],
] as const)("keeps the words of a %s turn beside its status", (state, reason, notice) => {
  const { container } = mount([...running, turn(5, state, reason)]);
  expect(container.textContent).toContain(parts[0]);
  expect(container.textContent).toContain(parts[1]);
  expect(screen.getByText(notice).closest("details")).toBeNull();
});

it("leaves the task receipt and the stop notice outside the fold", () => {
  mount([
    event(1, { kind: "user", text: "Fix it", fingerprint: "" }),
    turn(2, "running"),
    turn(3, "uncertain", "engine_exit"),
    turn(4, "running", "continuing"),
    answer(12, text, false, shape),
    event(13, { kind: "effectEnded", operation: "track_turn", success: true, receipt: '{"task":12,"auto":true}' }),
    turn(14, "completed"),
  ]);
  expect(disclosure().open).toBe(false);
  expect(screen.getByRole("group", { name: "Tracked task" }).closest("details")).toBeNull();
  expect(screen.getByText(/^Continued after/).closest("details")).toBeNull();
});

it("asks for worker access with the final answer, without its marker", () => {
  const asked = `${parts[0]}\n\nMay I start one?\n[[worker-permission]]`;
  const at = parts[0].length + 2;
  const [row] = rows([
    answer(5, asked, false, { version: 1, total: 1, steps: [{ label: "Read", at }], answer: { start: at, end: asked.length } }),
    turn(6, "completed"),
  ]);
  expect([row.needsWorkers, row.answer]).toEqual([true, ["May I start one?"]]);
});

it("renders the same reply after a reload, on desktop and in /app", async () => {
  request.mockResolvedValue(reply({ page: { records: settled, nextBefore: null } }));
  const previous = window.location.href;
  const seen: string[] = [];
  for (const path of ["/", "/app", "/app"]) {
    window.history.replaceState({}, "", path);
    render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
    await screen.findByText("All good");
    expect(disclosure().open).toBe(false);
    seen.push(screen.getByRole("article").innerHTML);
    cleanup();
  }
  window.history.replaceState({}, "", previous);
  const plain = seen.map((html) => html.replace(/(id|for|aria-\w+)="[^"]*"/g, ""));
  expect(plain[1]).toBe(plain[0]);
  expect(plain[2]).toBe(plain[0]);
});
