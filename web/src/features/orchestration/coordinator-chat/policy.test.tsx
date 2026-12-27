// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { PolicyPanel } from "./Policy";
import { record, reply } from "./fixtures";

afterEach(cleanup);
function mount(task: number | null = 2, canAssign = true) {
  const request = vi
    .fn()
    .mockResolvedValueOnce({
      kind: "policy",
      rows: [{ id: "r", detail: "Read a", remaining: 70, pending: true, task }],
    })
    .mockResolvedValue({ kind: "policy", rows: [] });
  const snapshot = reply({
    canAssign,
    page: {
      nextBefore: null,
      records: [
        {
          ...record(9, ""),
          item: {
            kind: "tool",
            name: "file_read",
            summary: "Awaiting approval",
            allowed: false,
          },
        },
      ],
    },
  }).snapshot;
  render(() => <PolicyPanel snapshot={snapshot} request={request} />);
  return request;
}
it.each([
  ["Allow once", "once"],
  ["Allow for this task (10 min)", "task"],
  ["Deny", "deny"],
])("sends %s for this generation and request only", async (label, choice) => {
  const request = mount();
  fireEvent.click(await screen.findByText(label));
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith({
      kind: "policy",
      generation: 2,
      edit: { kind: "decide", choice, id: "r" },
    }),
  );
  await waitFor(() => expect(screen.queryByText("Read a")).toBeNull());
});
it("withholds task approval without a task and disables decisions without assign", async () => {
  mount(null, false);
  expect(
    ((await screen.findByText("Allow once")) as HTMLButtonElement).disabled,
  ).toBe(true);
  expect(screen.queryByText(/Allow for this task/)).toBeNull();
});
it("sends fixed recipe fields and defaults to ask", async () => {
  const request = mount();
  await screen.findByText("Read a");
  fireEvent.click(screen.getByLabelText("Named recipe"));
  const button = await screen.findByText("Add recipe");
  for (const [label, value] of [
    ["Space-relative path", "src"],
    ["Recipe name", "check"],
    ["Fixed arguments", "-s check"],
  ]) {
    fireEvent.input(screen.getByLabelText(label), { target: { value } });
  }
  const form = button.closest("form");
  if (!form) throw Error();
  fireEvent.submit(form);
  await waitFor(() =>
    expect(request).toHaveBeenLastCalledWith({
      kind: "policy",
      generation: 2,
      edit: {
        kind: "recipe",
        name: "check",
        args: ["-s", "check"],
        cwd: "src",
        seconds: 30,
        minutes: 10,
        automatic: false,
        program: "/usr/bin/make",
      },
    }),
  );
});

it("explains missing isolation without offering permission controls", async () => {
  const request = vi.fn().mockResolvedValue({
    kind: "policy",
    rows: [],
    unavailable:
      "direct actions are not available on this machine. The host blocked Bubblewrap network namespace setup.",
  });
  render(() => <PolicyPanel snapshot={reply().snapshot} request={request} />);
  fireEvent.click(screen.getByText("Direct action permissions"));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain(
    "direct actions are not available on this machine",
  );
  expect(alert.textContent).toContain("network namespace");
  expect(screen.queryByText("Grant file access")).toBeNull();
  expect(request).toHaveBeenCalledWith({
    kind: "policy",
    generation: 2,
    edit: { kind: "list" },
  });
});
