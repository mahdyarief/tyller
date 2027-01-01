import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { MessageForm } from "../WorkerHandoff";
import type { Run, WorkerRequest, WorkerResult } from "../WorkerPanel";

afterEach(cleanup);

function setup() {
  const [run, change] = createSignal<Run>({
    runId: "one", tabName: "test", revision: 4, status: "question",
    questionRevision: 8, recipient: "person", choices: ["CSV", "JSON"],
    suggestedIndex: 1, canTakeover: false, canSend: true,
  });
  const send = vi.fn<(request: WorkerRequest) => Promise<WorkerResult>>()
    .mockResolvedValue({ runs: [] });
  const view = render(() => (
    <MessageForm
      scope={{ spaceId: "A", activationEpoch: 3, bootId: "boot" }}
      run={run()}
      send={send}
      onSnapshot={vi.fn()}
      disabled={false}
    />
  ));
  return { view, send, change };
}

it("sends only inbox text and retains the same reply identity through a disconnect", async () => {
  const { view, send } = setup();
  send.mockRejectedValueOnce(new Error("disconnected"));
  fireEvent.click(view.getByRole("button", { name: "JSON Recommended" }));
  flush();
  expect(send).not.toHaveBeenCalled();
  const reply = view.getByRole("button", { name: "Send answer" });
  fireEvent.click(reply);
  await view.findByRole("alert");
  fireEvent.click(reply);
  await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  expect(send.mock.calls[0][0]).toMatchObject({
    kind: "sendMessage", runId: "one", revision: 4, questionRevision: 8, message: "JSON",
  });
  expect(send.mock.calls[1]).toEqual(send.mock.calls[0]);
});

it("drops a stale draft when a question changes and blocks a read-only session", () => {
  const { view, send, change } = setup();
  fireEvent.input(view.getByRole("textbox"), { target: { value: "old" } });
  flush();
  change((run) => ({ ...run, questionRevision: 9, canSend: false }));
  flush();
  expect((view.getByRole("textbox") as HTMLTextAreaElement).value).toBe("");
  fireEvent.click(view.getByRole("button", { name: "CSV" }));
  fireEvent.click(view.getByRole("button", { name: "Send answer" }));
  fireEvent.submit(view.getByRole("form"));
  expect(send).not.toHaveBeenCalled();
});
