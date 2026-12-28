// @vitest-environment jsdom

import type { ChatRecord_Serialize, ChatRequest } from "@/core/bindings";
import { parseMarkmap } from "@/features/markdown/lib/markmap";
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import type { WorkerSession } from "../WorkerPanel";
import { record, reply } from "./fixtures";
import { HistoryRow } from "./HistoryRow";
import { rows } from "./history";

const api = vi.hoisted(() => ({ coordinatorChat: vi.fn(), fsStat: vi.fn() }));
const [revision, publish] = createSignal(1);
vi.mock("@/core/bindings", () => ({ commands: api }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({
    get value() { return { activationEpoch: 4, generation: 2, revision: revision() }; },
  }),
  useStateStreamToken: () => () => "open",
}));
afterEach(() => { cleanup(); vi.resetAllMocks(); publish(1); });

const title = "Hemat waktu";
const question = "buatkan saya mindmap bagaimana cara menghemat waktu";
const file = "hemat-waktu.mm.md";
const attachment: ChatRecord_Serialize = { ...record(2, ""), item: { kind: "mindMap", file, title } };
const session = (onOpenFile: (path: string) => void) => ({
  props: { worktreeRoot: "/space" }, onOpenFile, catalog: () => undefined,
}) as unknown as WorkerSession;

it("opens the fake engine's Markmap once on the sending page, never on a peer or reload", async () => {
  const files = new Map<string, string>();
  const open = vi.fn((path: string) => {
    const map = parseMarkmap(files.get(path) ?? "", path);
    expect(map.root.content).toContain(title);
  });
  const peer = vi.fn();
  api.fsStat.mockResolvedValue({ kind: "file" });
  let created = false;
  api.coordinatorChat.mockImplementation(async ({ action }: ChatRequest) => {
    if (action.kind === "sendMessage") {
      expect(action.text).toBe(question);
      files.set(`/space/${file}`, "# Hemat waktu\n\n- Rencana\n  - Prioritas\n");
      created = true;
      return { kind: "accepted", request: action.request, turn: "t" };
    }
    return reply({ change: { activationEpoch: 4, generation: 2, revision: created ? 3 : 1 },
      page: { nextBefore: null, records: created ? [attachment, record(3, "Peta sudah dibuat.")] : [] } });
  });
  const sender = session(open);
  const other = session(peer);
  const mount = (s: WorkerSession) => render(() => <CoordinatorChat session={s} spaceId="a" activationEpoch={4} />);
  const page = mount(sender);
  const input = await screen.findByRole("textbox");
  mount(other);
  await screen.findAllByRole("textbox");
  fireEvent.input(input, { target: { value: question } });
  flush();
  fireEvent.click(screen.getAllByText("Send")[0]);
  await waitFor(() => expect(open).toHaveBeenCalledWith("/space/hemat-waktu.mm.md"));
  publish(3);
  flush();
  await waitFor(() => expect(screen.getAllByText("Mind map · Hemat waktu")).toHaveLength(2));
  expect(peer).not.toHaveBeenCalled();
  page.unmount();
  mount(sender);
  await waitFor(() => expect(screen.getAllByText("Mind map · Hemat waktu")).toHaveLength(2));
  expect(open).toHaveBeenCalledTimes(1);
  api.fsStat.mockRejectedValue(new Error("No such file or directory"));
  fireEvent.click(screen.getAllByText("Open")[0]);
  await screen.findByText("File deleted");
  expect(peer).not.toHaveBeenCalled();
});

it.each(["completed", "failed"] as const)("groups four equal failures on a %s turn", state => {
  const events: ChatRecord_Serialize[] = [1, 2, 3, 4].map(seq => ({
    ...record(seq, ""), item: { kind: "tool", name: "file_write", summary: "Failed · Invalid request", allowed: false },
  }));
  events.push(record(5, "Jawaban"), { ...record(6, ""), item: { kind: "turn", state, reason: null } });
  const row = rows(events)[0];
  render(() => <HistoryRow row={row} />);
  const line = screen.getByText("Failed · Invalid request ×4");
  expect(line.className.includes("destructive")).toBe(state === "failed");
});
