import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import WorkerHandoff, { MessageForm } from "../WorkerHandoff";
import type {
  Run,
  WorkerRequest,
  WorkerResult,
} from "../WorkerPanel";

afterEach(cleanup);
const scope = { spaceId: "A", activationEpoch: 1, bootId: "boot" };
const run = (patch: Partial<Run> = {}): Run => ({
  runId: "r1",
  tabName: "implement",
  status: "running",
  revision: 3,
  canTakeover: false,
  canSend: true,
  ...patch,
});

function setup(overrides: { run?: Run; onOpen?: (p: string) => void } = {}) {
  const send = vi
    .fn<(r: WorkerRequest) => Promise<WorkerResult>>()
    .mockResolvedValue({ runs: [] });
  const view = render(() => (
    <WorkerHandoff
      scope={scope}
      run={overrides.run ?? run()}
      disabled={false}
      send={send}
      onOpen={overrides.onOpen ?? vi.fn()}
    />
  ));
  return { view, send };
}

function setupForm() {
  const send = vi
    .fn<(r: WorkerRequest) => Promise<WorkerResult>>()
    .mockResolvedValue({ runs: [] });
  const onSnapshot = vi.fn();
  const view = render(() => (
    <MessageForm
      scope={scope}
      run={run()}
      disabled={false}
      send={send}
      onSnapshot={onSnapshot}
    />
  ));
  return { view, send, onSnapshot };
}

it("sends a scoped targeted message with one request id and refreshes", async () => {
  const { view, send, onSnapshot } = setupForm();
  fireEvent.input(view.getByRole("textbox", { name: "Message to implement" }), {
    target: { value: "check the diff" },
  });
  flush();
  fireEvent.submit(view.getByRole("form", { name: "Send message to implement" }));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  const request = send.mock.calls[0][0];
  expect(request).toMatchObject({
    kind: "sendMessage",
    spaceId: "A",
    activationEpoch: 1,
    bootId: "boot",
    runId: "r1",
    revision: 3,
    message: "check the diff",
  });
  expect(view.getAllByRole("textbox")).toHaveLength(1);
  expect((request as { requestId: string }).requestId).toMatch(/^[0-9a-f]{32}$/);
  await waitFor(() => expect(onSnapshot).toHaveBeenCalledWith([]));
  expect(
    (view.getByRole("textbox", { name: "Message to implement" }) as HTMLTextAreaElement)
      .value,
  ).toBe("");
});

it("reuses the same request id on retry and preserves the draft on failure", async () => {
  const { view, send } = setupForm();
  send.mockRejectedValueOnce(new Error("disconnected"));
  fireEvent.input(view.getByRole("textbox", { name: "Message to implement" }), {
    target: { value: "retry me" },
  });
  flush();
  fireEvent.submit(view.getByRole("form", { name: "Send message to implement" }));
  await view.findByRole("alert");
  expect(
    (view.getByRole("textbox", { name: "Message to implement" }) as HTMLTextAreaElement)
      .value,
  ).toBe("retry me");
  fireEvent.submit(view.getByRole("form", { name: "Send message to implement" }));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]);
});

it("keeps the in-flight submission single while pending", async () => {
  const { view, send } = setupForm();
  send.mockImplementationOnce(() => new Promise<WorkerResult>(() => {}));
  fireEvent.input(view.getByRole("textbox", { name: "Message to implement" }), {
    target: { value: "once" },
  });
  flush();
  fireEvent.submit(view.getByRole("form", { name: "Send message to implement" }));
  fireEvent.submit(view.getByRole("form", { name: "Send message to implement" }));
  expect(send).toHaveBeenCalledTimes(1);
});

it("renders the inbox and revalidates an artifact before opening it", async () => {
  const onOpen = vi.fn();
  const { view, send } = setup({
    onOpen,
    run: run({
      canSend: false,
      messages: [
        { sender: "coordinator", text: "look here", artifact: "src/lib.rs" },
        { sender: "review", text: "plain note" },
      ],
    }),
  });
  const inbox = view.getByRole("group", { name: "Inbox for implement" });
  expect(inbox.textContent).toContain("coordinator: look here");
  expect(inbox.textContent).toContain("review: plain note");
  expect(view.queryByRole("form")).toBeNull();
  send.mockResolvedValueOnce({ runs: [], path: "/root/src/lib.rs" });
  fireEvent.click(view.getByRole("button", { name: "Open artifact src/lib.rs for implement" }));
  await waitFor(() =>
    expect(onOpen).toHaveBeenCalledWith("/root/src/lib.rs"),
  );
  expect(send.mock.calls[0][0]).toMatchObject({
    kind: "resolveArtifact",
    runId: "r1",
    revision: 3,
    artifact: "src/lib.rs",
  });
});

it("does not open an artifact the host did not resolve", async () => {
  const onOpen = vi.fn();
  const { view, send } = setup({
    onOpen,
    run: run({ messages: [{ sender: "coordinator", text: "x", artifact: "a.txt" }] }),
  });
  send.mockResolvedValueOnce({ runs: [] });
  fireEvent.click(view.getByRole("button", { name: "Open artifact a.txt for implement" }));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  expect(onOpen).not.toHaveBeenCalled();
});

it("opens a reported result file and shows a refusal to someone who cannot send", async () => {
  const onOpen = vi.fn();
  const { view, send } = setup({
    onOpen,
    run: run({ canSend: false, report: "Done", artifact: "out/report.md" }),
  });
  const open = view.getByRole("button", {
    name: "Open artifact out/report.md for implement",
  });
  send.mockRejectedValueOnce(new Error("not_found"));
  fireEvent.click(open);
  expect((await view.findByRole("alert")).textContent).toContain(
    "This file cannot be opened.",
  );
  expect(onOpen).not.toHaveBeenCalled();
  send.mockResolvedValueOnce({ runs: [], path: "/root/out/report.md" });
  fireEvent.click(open);
  await waitFor(() => expect(onOpen).toHaveBeenCalledWith("/root/out/report.md"));
  expect(send.mock.lastCall?.[0]).toMatchObject({
    kind: "resolveArtifact",
    artifact: "out/report.md",
  });
});

it("lets the panel uncover a file already opened by the browser host", async () => {
  const onOpen = vi.fn();
  const { view, send } = setup({
    onOpen,
    run: run({ artifact: "out/report.md", report: "Done" }),
  });
  send.mockResolvedValueOnce({ path: "/checkout/out/report.md", opened: true });
  fireEvent.click(view.getByRole("button", { name: /Open artifact/ }));
  await waitFor(() => expect(onOpen).toHaveBeenCalledWith("/checkout/out/report.md", true));
  expect(onOpen).toHaveBeenCalledTimes(1);
});
