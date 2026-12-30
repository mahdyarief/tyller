// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { EngineSelector } from "./Engine";
import { reply } from "./fixtures";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(manage = true) {
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  const data = reply({
    chats: {
      current: "base",
      home: "base",
      fallback: "base",
      revision: 1,
      items: [],
      tasks: {},
      reviewRequired: true,
    },
  });
  const hold = vi.fn();
  const request = vi.fn().mockResolvedValue({
    kind: "preview",
    model: null,
    review: "new",
    full: "history and notes",
    without_notes: "history",
    empty: "notes",
    empty_without_memory: "instructions",
  });
  render(() => (
    <EngineSelector
      access={{ ...data.access, rights: { ...data.access.rights, manage } }}
      snapshot={data.snapshot}
      disabled={false}
      request={request}
      refresh={vi.fn()}
      onHold={hold}
    />
  ));
  return { request, hold };
}

it("keeps sends on hold until the sole agent has a new approval", async () => {
  const { request, hold } = mount();
  await waitFor(() => expect(hold).toHaveBeenLastCalledWith(true));
  expect(request).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Review context"));
  const label = await screen.findByText("Show context");
  const summary = label.closest("summary");
  const details = label.closest("details");
  const review = label.closest(".context-review");
  const arrow = summary?.querySelector("svg");
  if (!summary || !details || !review || !arrow) throw Error("No disclosure");
  expect(review.contains(screen.getByText("Confirm context"))).toBe(true);
  expect(review.contains(screen.getByText("Cancel"))).toBe(true);
  expect(details.open).toBe(false);
  summary.focus();
  expect(document.activeElement).toBe(summary);
  for (const target of [label, summary, arrow]) {
    const open = details.open;
    fireEvent.click(target);
    expect(details.open).toBe(!open);
    expect(request).toHaveBeenCalledOnce();
    expect(hold).toHaveBeenLastCalledWith(true);
  }
  await screen.findByText("instructions");
  expect(request).toHaveBeenCalledWith(
    expect.objectContaining({ kind: "setChoice", engine: "codex" }),
  );
  fireEvent.click(screen.getByLabelText("Include memory"));
  fireEvent.click(screen.getByLabelText("Recent conversation and tasks"));
  await screen.findByText("history and notes");
  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByText("Confirm context")).toBeNull());
  expect(hold).toHaveBeenLastCalledWith(true);
  expect(request).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByText("Review context"));
  const confirm = await screen.findByText("Confirm context");
  request.mockResolvedValueOnce({ kind: "changed" });
  fireEvent.click(confirm);
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith({
      kind: "confirmEngine",
      engine: "codex",
      review: "new",
      generation: 2,
      sharing: "emptyWithoutMemory",
    }),
  );
  expect(request).toHaveBeenCalledTimes(3);
  expect(hold).toHaveBeenLastCalledWith(true);
});

it("requires management rights to replace an approval", async () => {
  const { request, hold } = mount(false);
  await screen.findByText(/Ask a Space manager/);
  expect(hold).toHaveBeenLastCalledWith(true);
  expect(screen.queryByText("Review context")).toBeNull();
  expect(request).not.toHaveBeenCalled();
});

it("returns to the same review button on Cancel, Close and Escape", async () => {
  const { request, hold } = mount();
  const trigger = screen.getByRole("button", { name: "Review context" });
  for (const method of ["Cancel", "Close", "Escape"]) {
    if (method === "Escape") trigger.focus();
    fireEvent.click(trigger);
    const cancel = await screen.findByRole("button", { name: "Cancel" });
    cancel.focus();
    if (method === "Escape") fireEvent.keyDown(cancel, { key: "Escape" });
    else fireEvent.click(screen.getByRole("button", { name: method }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement === trigger).toBe(true));
    expect(hold).toHaveBeenLastCalledWith(true);
  }
  expect(request).toHaveBeenCalledTimes(3);
});

it("leaves focus in the new chat when the reviewing panel disappears", async () => {
  mount();
  fireEvent.click(screen.getByText("Review context"));
  const close = await screen.findByRole("button", { name: "Close" });
  close.focus();
  cleanup();
  render(() => <input aria-label="New chat" />);
  const field = screen.getByLabelText("New chat");
  field.focus();
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(document.activeElement).toBe(field);
});
