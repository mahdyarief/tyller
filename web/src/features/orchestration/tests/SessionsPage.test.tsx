import {
  cleanup,
  fireEvent,
  render,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import SessionsPage from "../SessionsPage";

const ipc = vi.hoisted(() => ({
  agentSessionsList: vi.fn(),
  agentSessionsSearch: vi.fn(),
  agentSessionContinue: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: ipc }));

let activity: () => string;
vi.mock("@/core/state", () => ({
  useTopic: (name: string) => ({
    get value() {
      if (name === "workspace")
        return { spaces: [{ id: "here", root: "/project" }] };
      return { pane: { activity: activity() } };
    },
  }),
}));

const inSpace = {
  key: "opaque-1",
  agent: "claude",
  title: "Fix layout",
  cwd: "/project/client",
  branch: "main",
  lastActiveAt: 1735084800000,
  tabId: null,
};

const outside = {
  ...inSpace,
  key: "opaque-2",
  agent: "codex",
  title: "Write fixtures",
  cwd: "/project-other",
  branch: null,
  tabId: 27,
};

beforeEach(() => {
  vi.resetAllMocks();
  activity = () => "idle";
  ipc.agentSessionsList.mockResolvedValue({
    rows: [inSpace, outside],
    more: true,
  });
  ipc.agentSessionsSearch.mockResolvedValue([outside]);
  ipc.agentSessionContinue.mockResolvedValue(27);
});

afterEach(cleanup);

it("groups by folder, searches on the host, and opens using the opaque key", async () => {
  const focus = vi.fn();
  const page = render(() => <SessionsPage spaceId="here" focus={focus} />);
  await page.findByRole("region", { name: "This Space" });
  expect(
    within(page.getByRole("region", { name: "This Space" })).getByRole(
      "button",
      { name: "Continue Fix layout" },
    ),
  ).toBeTruthy();
  expect(
    within(page.getByRole("region", { name: "Other sessions" })).getByRole(
      "button",
      { name: "Open Write fixtures" },
    ),
  ).toBeTruthy();
  expect(page.getByText("Search to find older sessions.")).toBeTruthy();

  fireEvent.input(page.getByRole("searchbox"), {
    target: { value: "fixtures" },
  });
  await waitFor(() =>
    expect(ipc.agentSessionsSearch).toHaveBeenCalledWith("here", "fixtures"),
  );
  await waitFor(() =>
    expect(page.queryByRole("region", { name: "This Space" })).toBeNull(),
  );
  fireEvent.click(page.getByRole("button", { name: "Open Write fixtures" }));
  expect(ipc.agentSessionContinue).toHaveBeenCalledWith("opaque-2");
  await waitFor(() => expect(focus).toHaveBeenCalledWith(27));
});

it("refreshes after a turn and displays a refused continuation", async () => {
  const [state, setState] = createSignal("working");
  activity = state;
  const focus = vi.fn();
  ipc.agentSessionContinue.mockRejectedValue(
    new Error('"Session access has changed."'),
  );
  const page = render(() => <SessionsPage spaceId="here" focus={focus} />);
  await page.findByRole("button", { name: "Continue Fix layout" });
  await waitFor(() => expect(ipc.agentSessionsList).toHaveBeenCalledTimes(1));
  setState("finished");
  flush();
  await waitFor(() => expect(ipc.agentSessionsList).toHaveBeenCalledTimes(2));
  await waitFor(() =>
    expect(
      page.getByRole("button", { name: "Continue Fix layout" }),
    ).not.toHaveProperty("disabled", true),
  );
  fireEvent.click(page.getByRole("button", { name: "Continue Fix layout" }));
  const alert = await page.findByRole("alert");
  expect(alert.textContent).toBe("Session access has changed.");
  expect(focus).not.toHaveBeenCalled();
});
