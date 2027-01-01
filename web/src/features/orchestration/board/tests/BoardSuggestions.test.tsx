// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TaskSuggestions } from "../../TaskSuggestions";
import type { Run, WorkerSession } from "../../WorkerPanel";
import type { BoardReply, BoardSpace, BoardTask } from "../boardRequests";
import TaskBoard from "../TaskBoard";
import { boardReply, space, task } from "./fixtures";

const stream = vi.hoisted(() => ({
  topic: (_name: string): unknown => undefined,
  token: (): string | undefined => "one",
}));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => stream.token(),
  useTopic: (name: string) => ({
    get value() {
      return stream.topic(name);
    },
  }),
}));

const alpha = space("a", "Alpha");
const beta = space("b", "Beta");
const asking = (
  id: number,
  title: string,
  evidence = "r:1",
  more: Partial<BoardTask> = {},
) =>
  task(id, title, {
    status: "needs_you",
    reason: "question",
    attention: "question",
    runs: ["r"],
    evidence,
    ...more,
  });
let replies: Record<string, () => Promise<BoardReply> | BoardReply>;
let publish: (id: string, revision: number) => void;
let connect: (token: string | undefined) => void;

beforeEach(() => {
  vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  localStorage.clear();
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("max-width: 767px"),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  const [topics, setTopics] = createSignal<Record<string, unknown>>({});
  const [token, setToken] = createSignal<string | undefined>("one");
  stream.topic = (name) => topics()[name];
  stream.token = token;
  publish = (id, revision) => {
    setTopics((old) => ({
      ...old,
      [`workers:${id}`]: { activationEpoch: 1, revision },
    }));
    flush();
  };
  connect = (next) => {
    setToken(next);
    flush();
  };
  replies = {
    a: () => boardReply([asking(1, "Export")]),
    b: () =>
      boardReply([
        task(1, "Import", {
          status: "waiting",
          attention: "review",
          runs: ["x"],
        }),
      ]),
  };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

function open(spaces: BoardSpace[] = [alpha, beta], spaceId?: string) {
  const [shown, setSpaces] = createSignal(spaces);
  const calls = {
    switchSpace: vi.fn(),
    openTask: vi.fn(),
    close: vi.fn(),
    showWindow: vi.fn(async () => null),
  };
  render(() => (
    <TaskBoard
      spaces={shown()}
      spaceId={spaceId}
      currentKey={alpha.key}
      off={[]}
      paired={false}
      view={{ column: "done" }}
      send={
        (async (request: { spaceId: string }) =>
          replies[request.spaceId]()) as never
      }
      {...calls}
    />
  ));
  return { ...calls, setSpaces };
}
const strip = () => screen.queryByRole("region", { name: "Suggestions" });
const items = () =>
  [...(strip()?.querySelectorAll("li") ?? [])].map((item) => item.textContent);
const button = (name: string) => screen.findByRole("button", { name });
const settle = () => new Promise((resolve) => setTimeout(resolve, 200));

it("suggests over all Spaces with their names, and over one without", async () => {
  open();
  await button("Open #1 Import in Beta");
  await vi.waitFor(() => expect(items()).toHaveLength(2));
  expect(items()[0]).toContain("Alpha · Asks a question you have not answered");
  expect(items()[1]).toContain("Beta · Its result is not reviewed yet");
  fireEvent.click(screen.getByRole("button", { name: /^Filter by Space/ }));
  fireEvent.click(
    within(await screen.findByRole("group", { name: "Spaces" })).getByRole(
      "button",
      { name: /^Beta/ },
    ),
  );
  flush();
  expect(items()).toHaveLength(1);
  expect(items()[0]).toContain("#1 Import");
  expect(items()[0]).not.toContain("Beta");
});

it("opens the task in its own Space from the keyboard's buttons", async () => {
  const { switchSpace, openTask } = open();
  const other = await button("Open #1 Import in Beta");
  other.focus();
  expect(document.activeElement).toBe(other);
  fireEvent.click(other);
  flush();
  expect(switchSpace).toHaveBeenCalledWith("b");
  fireEvent.click(await button("Open #1 Export in Alpha"));
  flush();
  await vi.waitFor(() => expect(openTask).toHaveBeenCalledWith(1, alpha.key));
});

it("follows the board feed", async () => {
  open([alpha]);
  await button("Open #1 Export");
  replies.a = () =>
    boardReply([task(1, "Export", { status: "done" }), task(2, "Later")]);
  publish("a", 2);
  await button("Open #2 Later");
  expect(items()).toHaveLength(1);
  expect(items()[0]).toContain("In the backlog, not started");
});

it("keeps a dismissal until the worker asks again, and moves the focus on", async () => {
  replies.a = () =>
    boardReply([asking(1, "Export"), asking(2, "Upload", "s:1")]);
  open([alpha]);
  fireEvent.click(await button("Dismiss #1 Export"));
  flush();
  expect(items()).toHaveLength(1);
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Open #2 Upload" }),
    ),
  );
  publish("a", 2);
  await settle();
  expect(items()).toHaveLength(1);
  replies.a = () => boardReply([asking(1, "Export", "r:2")]);
  publish("a", 3);
  await button("Open #1 Export");
});

it("shares a dismissal with the Tasks page under it, both ways", async () => {
  const run = (runId: string): Run => ({
    runId,
    tabName: "w",
    status: "question",
    revision: 9,
    questionRevision: 1,
    canTakeover: false,
  });
  // The second task has two workers that ask; their order says nothing.
  const both = asking(2, "Upload", "s:1,t:1", { runs: ["t", "s"] });
  replies.a = () => boardReply([asking(1, "Export"), both]);
  const session = {
    scope: { spaceId: "a" },
    catalog: () => ({ tasks: [asking(1, "Export"), both] }),
    runs: () => [run("t"), run("s"), run("r")],
    error: () => "",
  } as unknown as WorkerSession;
  const page = render(() => (
    <TaskSuggestions session={session} onOpen={vi.fn()} />
  ));
  fireEvent.click(
    within(page.container).getByRole("button", { name: "Dismiss #1 Export" }),
  );
  flush();
  open([alpha]);
  const dismiss = await vi.waitFor(() => {
    const found = document.querySelector<HTMLElement>(
      '[role="dialog"] [aria-label="Dismiss #2 Upload"]',
    );
    if (!found) throw new Error("not on the board yet");
    return found;
  });
  expect(
    document.querySelector('[role="dialog"] [aria-label="Dismiss #1 Export"]'),
  ).toBeNull();
  fireEvent.click(dismiss);
  flush();
  expect(document.querySelector('[aria-label="Suggestions"]')).toBeNull();
});

it("hides what it last knew after a restart, until each Space is read again", async () => {
  open();
  await button("Open #1 Export in Alpha");
  await button("Open #1 Import in Beta");
  connect(undefined);
  expect(strip()).toBeNull();
  // The cards stay, as before.
  expect(screen.getByRole("button", { name: "Export" })).toBeTruthy();
  let answer: ((reply: BoardReply) => void) | undefined;
  replies.b = () =>
    new Promise((resolve) => {
      answer = resolve;
    });
  connect("two");
  await button("Open #1 Export in Alpha");
  expect(items()).toHaveLength(1);
  await vi.waitFor(() => expect(answer).toBeTruthy());
  answer?.(
    boardReply([
      task(1, "Import", {
        status: "waiting",
        attention: "review",
        runs: ["x"],
      }),
    ]),
  );
  await button("Open #1 Import in Beta");
});

it("hides a Space whose read fails, and one that has not answered in a new run", async () => {
  const { setSpaces } = open([alpha]);
  await button("Open #1 Export");
  replies.a = () => Promise.reject(new Error("offline"));
  publish("a", 2);
  await vi.waitFor(() => expect(strip()).toBeNull());
  replies.a = () => new Promise(() => {});
  setSpaces([{ ...alpha, key: "next", bootId: "next" }]);
  flush();
  await settle();
  expect(strip()).toBeNull();
});

it("suggests nothing for a run that ended without a result", async () => {
  replies.a = () =>
    boardReply([
      task(1, "Export", {
        status: "waiting",
        attention: "exited",
        updatedAt: Date.now(),
      }),
    ]);
  open([alpha]);
  await button("Export");
  expect(strip()).toBeNull();
});

it("puts suggestions below the visible cards and keeps the same number from another Space", async () => {
  open();
  await button("Open #1 Import in Beta");
  fireEvent.click(screen.getByRole("radio", { name: "Working 1" }));
  flush();
  expect(items()).toHaveLength(1);
  expect(items()[0]).toContain("#1 Export");
  expect(strip()?.closest("[data-column]")?.getAttribute("data-column")).toBe(
    "working",
  );
  const work = screen.getByRole("button", { name: "Import" });
  expect(
    work.compareDocumentPosition(
      screen.getByRole("region", { name: "Suggestions" }),
    ) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  fireEvent.click(screen.getByRole("radio", { name: "Needs you 1" }));
  flush();
  expect(items()).toHaveLength(1);
  expect(items()[0]).toContain("#1 Import");
});

it("keeps the next backlog item reachable until its card has actually been shown", async () => {
  vi.unstubAllGlobals();
  replies.a = () =>
    boardReply(
      Array.from({ length: 51 }, (_, i) => task(i + 1, `Feature ${i + 1}`)),
    );
  open([alpha]);
  await button("Open #51 Feature 51");
  expect(items()).toHaveLength(1);
  fireEvent.click(await button("Show 1 more"));
  flush();
  await button("Feature 51");
  expect(strip()).toBeNull();
});

it("shows no repeated suggestion when the desktop already displays every candidate", async () => {
  vi.unstubAllGlobals();
  open();
  await button("Export");
  await button("Import");
  expect(strip()).toBeNull();
});

it("keeps both dismissals across tabs and distinguishes a matching task number in another Space", async () => {
  replies.a = () => boardReply([asking(1, "Export"), task(2, "Build")]);
  open();
  await button("Open #1 Export in Alpha");
  const select = (name: string) => {
    fireEvent.click(screen.getByRole("radio", { name }));
    flush();
  };
  select("Backlog 1");
  fireEvent.click(await button("Dismiss #1 Export in Alpha"));
  flush();
  select("Needs you 1");
  fireEvent.click(await button("Dismiss #2 Build in Alpha"));
  flush();
  select("Backlog 1");
  expect(items()).toHaveLength(1);
  await button("Open #1 Import in Beta");
  select("Done 0");
  expect(items()).toHaveLength(1);
  replies.a = () => boardReply([asking(1, "Export", "r:2"), task(2, "Build")]);
  publish("a", 2);
  await button("Open #1 Export in Alpha");
  expect(items()).toHaveLength(2);
});
