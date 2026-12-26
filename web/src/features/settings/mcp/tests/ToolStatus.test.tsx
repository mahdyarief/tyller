import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createEffect, createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { createToolStatus, ToolStatus } from "../ToolStatus";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const missing = {
  agent: "codex",
  name: "docs",
  status: "Missing",
  reason: "Executable not found on the host PATH.",
};

function mount() {
  const [root, setRoot] = createSignal("/one");
  render(() => {
    const status = createToolStatus();
    createEffect(root, (project) => void status.refresh(project));
    return (
      <>
        <button type="button" onClick={() => void status.refresh(root())}>
          Refresh
        </button>
        <ToolStatus
          warning={status.warning({
            name: "docs",
            agents: ["claude"],
            entry: {},
          })}
        />
        <ToolStatus
          warning={status.warning({
            name: "docs",
            agents: ["codex"],
            entry: {},
          })}
        />
        <ToolStatus
          warning={status.warning({
            name: "other",
            agents: ["codex"],
            entry: {},
          })}
        />
      </>
    );
  });
  flush();
  return setRoot;
}

afterEach(() => {
  cleanup();
  invoke.mockReset();
});

it("warns only for the missing variant and rechecks on manual refresh", async () => {
  invoke.mockResolvedValueOnce([
    missing,
    { ...missing, agent: "claude", status: "Executable found" },
    { ...missing, name: "other", status: "Unchecked" },
  ]);
  mount();
  const warning = await screen.findByText("not found");
  expect(warning.title).toContain(missing.reason);
  expect(warning.title).toContain("codex");
  expect(invoke).toHaveBeenCalledWith("mcp_config_diagnostics", {
    root: "/one",
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  invoke.mockResolvedValueOnce([{ ...missing, status: "Disabled" }]);
  fireEvent.click(screen.getByText("Refresh"));
  await vi.waitFor(() => expect(screen.queryByText("not found")).toBeNull());
  expect(invoke).toHaveBeenCalledTimes(2);
});

it("discards old projects and keeps failures out of the row", async () => {
  let finish: (result: unknown) => void = () => {};
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const setRoot = mount();
  invoke.mockRejectedValueOnce(new Error("FAKE"));
  setRoot("/two");
  flush();
  finish([missing]);
  await Promise.resolve();
  flush();
  expect(invoke).toHaveBeenLastCalledWith("mcp_config_diagnostics", {
    root: "/two",
  });
  expect(screen.queryByText("not found")).toBeNull();
  expect(screen.queryByText("FAKE")).toBeNull();
});
