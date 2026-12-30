// @vitest-environment jsdom

import type { ChatRequest } from "@/core/bindings";
import type { CodeEditorProps } from "@/features/editor/CodeEditor";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { memoryFixture, memoryUpdateFixture, reply } from "./fixtures";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "connected",
}));
vi.mock("@/features/editor/CodeEditor", () => ({
  CodeEditor: (p: CodeEditorProps) => (
    <textarea
      aria-label={p.ariaLabel}
      value={p.content}
      onInput={(e) => p.onChange?.(e.currentTarget.value)}
    />
  ),
}));
beforeEach(() => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("reduced-motion"),
  }));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  request.mockReset();
});
function mount(readOnly = false) {
  const [space, change] = createSignal("a");
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "snapshot" ? reply({ readOnly }) : memoryFixture,
  );
  render(() => <CoordinatorChat spaceId={space()} activationEpoch={4} />);
  return change;
}
async function menu() {
  fireEvent.click(await screen.findByLabelText("Chat settings"));
  fireEvent.click(await screen.findByText("Memory"));
}
async function click(text: string) {
  fireEvent.click(await screen.findByText(text));
  flush();
}
const draft = () =>
  screen.getByLabelText("Memory draft") as HTMLTextAreaElement;

it("reads on demand, cancels a line deletion and saves with the document revision", async () => {
  mount();
  await screen.findByText("Hello");
  expect(request).toHaveBeenCalledTimes(1);
  await menu();
  await click("What Forget changes");
  expect(screen.getByText(/Reworded facts/)).toBeTruthy();
  expect(screen.getByText(/skips notes once/)).toBeTruthy();
  await click("Edit");
  expect(request).toHaveBeenLastCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "memoryRead", generation: 2, document: "index" },
  });
  fireEvent.click(screen.getByLabelText("Delete line 1"));
  await waitFor(() => expect(draft().value).toBe(""));
  await click("Cancel");
  await click("Edit");
  expect(draft().value).toBe(memoryFixture.text);
  fireEvent.input(draft(), { target: { value: "New fact" } });
  await click("Save");
  await waitFor(() =>
    expect(request).toHaveBeenCalledWith({
      spaceId: "a",
      activationEpoch: 4,
      action: {
        kind: "memorySave",
        generation: 2,
        document: "index",
        text: "New fact",
        revision: "rev1",
      },
    }),
  );
  await screen.findByText("Edit");
});
it("keeps the local draft on conflict and uses the second client's revision after reload", async () => {
  mount();
  await menu();
  await click("Edit");
  fireEvent.input(draft(), { target: { value: "Mine" } });
  request
    .mockRejectedValueOnce({ code: "memory_conflict" })
    .mockResolvedValueOnce({
      ...memoryFixture,
      text: "Theirs",
      author: "you",
      revision: "rev2",
    });
  await click("Save");
  await click("Reload and keep draft");
  await screen.findByText("Theirs");
  await screen.findByText(/Last changed by you/);
  expect(screen.queryByText("Memory changed outside this chat.")).toBeNull();
  expect(draft().value).toBe("Mine");
  await click("Save");
  await waitFor(() =>
    expect(request).toHaveBeenCalledWith(
      expect.objectContaining({
        action: expect.objectContaining({
          kind: "memorySave",
          revision: "rev2",
          text: "Mine",
        }),
      }),
    ),
  );
});
it("shows inert Markdown without editing controls on a view-only device", async () => {
  mount(true);
  await screen.findByText("Hello");
  request.mockResolvedValueOnce({
    ...memoryFixture,
    text: "[file](a.md) ![remote](https://example.invalid/a) <img src=x> **safe**",
  });
  await menu();
  await screen.findByText("View only");
  await screen.findByText("safe");
  await screen.findByText(/Last changed by the bot/);
  expect(screen.queryByText("Edit")).toBeNull();
  expect(screen.getByRole("dialog").querySelector("a,img,script")).toBeNull();
});
it("drops a read that arrives after switching Space", async () => {
  const change = mount();
  await screen.findByText("Hello");
  let resolve!: (value: unknown) => void;
  request.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  await menu();
  await screen.findByText("Working…");
  change("b");
  await waitFor(() =>
    expect(request).toHaveBeenCalledWith(
      expect.objectContaining({ spaceId: "b" }),
    ),
  );
  resolve({ ...memoryFixture, text: "Private A" });
  await screen.findByText("Hello");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByText("Private A")).toBeNull();
});
it("requires review before saving a private legacy draft", async () => {
  mount();
  await screen.findByText("Hello");
  request.mockResolvedValueOnce({ ...memoryFixture, legacy: true });
  await menu();
  await click("Review and save");
  expect(draft().value).toBe(memoryFixture.text);
  expect(request).toHaveBeenCalledTimes(2);
  await click("Save");
  await screen.findByText("Edit");
});
it("shows the first receipt, opens memory and undoes only the latest update", async () => {
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "snapshot"
      ? reply({ page: { records: [memoryUpdateFixture], nextBefore: null } })
      : memoryFixture,
  );
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Memory added: Prefer concise answers");
  const details = screen.getByText("1 memory note").closest("details");
  expect(details?.open).toBe(false);
  expect(screen.getByText("Undo").closest("details")).toBe(details);
  fireEvent.click(screen.getByText("1 memory note"));
  await screen.findByText(/Every agent selected/);
  await click("Undo");
  await screen.findByText("Memory update undone.");
  expect(request).toHaveBeenCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "memoryUndo", generation: 2, undo: "undo1" },
  });
  expect(screen.queryByText("Undo")).toBeNull();
  await click("Open Memory");
  await screen.findByText("Edit");
});

it("shows what a daily tidy took away and keeps its undo after later changes", async () => {
  const tidied = {
    ...memoryUpdateFixture,
    seq: 1,
    turn: null,
    item: { ...memoryUpdateFixture.item, first: false, change: "tidied" as const, undo: "tidy-1", fact: "“Totals as CSV” (replaced later)" },
  };
  const later = { ...memoryUpdateFixture, seq: 2, turn: null, item: { ...memoryUpdateFixture.item, first: false, undo: "" } };
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "snapshot"
      ? reply({ page: { records: [tidied, later], nextBefore: null } })
      : memoryFixture,
  );
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Memory tidied: “Totals as CSV” (replaced later)");
  await click("Undo");
  await screen.findByText("Memory update undone.");
  expect(request).toHaveBeenCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "memoryUndo", generation: 2, undo: "tidy-1" },
  });
});

it("reads a new topic before saving it and previews the draft without live links", async () => {
  mount();
  await menu();
  const input = await screen.findByLabelText("Topic name");
  request.mockResolvedValueOnce({
    ...memoryFixture,
    document: "deploy",
    text: "",
    revision: "new",
    author: null,
  });
  fireEvent.input(input, { target: { value: "deploy" } });
  await click("Open topic");
  await screen.findByText("No notes yet.");
  await screen.findByText(/Last editor unknown/);
  expect(request).toHaveBeenLastCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "memoryRead", generation: 2, document: "deploy" },
  });
  await click("Edit");
  const text = "[deploy guide](local.md)";
  fireEvent.input(draft(), { target: { value: text } });
  await click("Rendered");
  expect((await screen.findByText("deploy guide")).closest("a")).toBeNull();
  request.mockResolvedValueOnce({
    ...memoryFixture,
    document: "deploy",
    text,
    revision: "saved",
    author: "you",
  });
  await click("Save");
  await screen.findByText(/Last changed by you/);
  expect(request).toHaveBeenCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: {
      kind: "memorySave",
      generation: 2,
      document: "deploy",
      text,
      revision: "new",
    },
  });
});

it("uses the host author even when an old bot fact still matches after outside editing", async () => {
  const snapshot = reply({
    page: { records: [memoryUpdateFixture], nextBefore: null },
  });
  snapshot.access.rights.manage = false;
  request.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "snapshot"
      ? snapshot
      : { ...memoryFixture, author: "outside", revision: "external" },
  );
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Memory added: Prefer concise answers");
  fireEvent.click(screen.getByText("1 memory note"));
  expect(screen.queryByText("Undo")).toBeNull();
  await click("Open Memory");
  await screen.findByText("View only");
  await screen.findByText(/Changed outside this chat/);
  await screen.findByText("Memory changed outside this chat.");
  expect(screen.queryByText("Edit")).toBeNull();
  expect(request).toHaveBeenLastCalledWith({
    spaceId: "a",
    activationEpoch: 4,
    action: { kind: "memoryRead", generation: 2, document: "index" },
  });
});

it("renders receipt authors and changes, preserves older journals and hides superseded Undo", async () => {
  const records = [
    {
      ...memoryUpdateFixture,
      seq: 1,
      item: {
        ...memoryUpdateFixture.item,
        first: false,
        author: undefined,
        change: undefined,
      },
    },
    {
      ...memoryUpdateFixture,
      seq: 2,
      item: {
        ...memoryUpdateFixture.item,
        first: false,
        change: "corrected" as const,
        author: "you" as const,
      },
    },
    {
      ...memoryUpdateFixture,
      seq: 3,
      item: {
        ...memoryUpdateFixture.item,
        first: false,
        change: "forgotten" as const,
        fact: "Fact removed",
      },
    },
    {
      ...memoryUpdateFixture,
      seq: 4,
      item: {
        ...memoryUpdateFixture.item,
        first: false,
        change: "undone" as const,
        fact: "Change undone",
        undo: "",
        author: "you" as const,
      },
    },
  ];
  request.mockResolvedValue(reply({ page: { records, nextBefore: null } }));
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  await screen.findByText("Memory updated: Prefer concise answers");
  await screen.findByText("Memory corrected: Prefer concise answers");
  await screen.findByText("Memory forgotten");
  await screen.findByText("Memory change undone");
  expect(screen.getAllByText("· You")).toHaveLength(2);
  expect(screen.getAllByText("· The bot")).toHaveLength(1);
  expect(screen.queryByText("Undo")).toBeNull();
});
