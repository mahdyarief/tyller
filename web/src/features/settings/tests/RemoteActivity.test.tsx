import { RemoteActivity } from "@/features/settings/RemoteActivity";
import { groupActivity } from "@/features/settings/remoteActivityModel";
import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it } from "vitest";

afterEach(cleanup);

it("groups only consecutive commands from the same device and access class within five seconds", () => {
  const entry = {
    timestampMs: 20_000,
    deviceId: "a",
    deviceName: "Tablet",
    cmd: "workspace_command",
    class: "control",
  };
  const groups = groupActivity([
    entry,
    { ...entry, timestampMs: 15_000 },
    { ...entry, timestampMs: 9_999 },
    { ...entry, timestampMs: 9_999, deviceId: "b" },
    { ...entry, timestampMs: 9_999 },
    { ...entry, timestampMs: 9_999, class: "view" },
    { ...entry, timestampMs: 9_999, cmd: "pty_write" },
    { ...entry, timestampMs: 9_999 },
  ]);
  expect(groups.map((group) => group.count)).toEqual([2, 1, 1, 1, 1, 1, 1]);
  expect(groups[0]).toEqual({ ...entry, count: 2 });
});

it("distinguishes an empty audit log from loading and failure", () => {
  render(() => <RemoteActivity entries={[]} />);
  expect(screen.getByText("No remote commands yet.")).toBeTruthy();
  cleanup();
  render(() => <RemoteActivity entries={null} />);
  expect(screen.getByText("Could not load remote commands.")).toBeTruthy();
  cleanup();
  render(() => <RemoteActivity />);
  expect(screen.getByText("Loading remote commands…")).toBeTruthy();
});

it("shows readable commands, raw names, device access and the latest time of a burst", () => {
  const timestampMs = Date.now() - 120_000;
  const entry = {
    timestampMs,
    deviceId: "abc123",
    deviceName: "Tablet",
    cmd: "workspace_set_space_view",
    class: "control",
  };
  const entries = [
    entry,
    { ...entry, timestampMs: timestampMs - 3000 },
    { ...entry, timestampMs: timestampMs - 10_000, cmd: "workspace_command" },
    {
      ...entry,
      timestampMs: timestampMs - 20_000,
      cmd: "future_command",
      class: "view",
    },
  ];
  render(() => <RemoteActivity entries={entries} />);
  expect(screen.getByText("Changed Space view")).toBeTruthy();
  expect(screen.getByTitle(entry.cmd)).toBeTruthy();
  expect(screen.getByText("×2")).toBeTruthy();
  expect(screen.getByText("Workspace action")).toBeTruthy();
  expect(screen.getByText("future_command")).toBeTruthy();
  expect(screen.getAllByText("Tablet")).toHaveLength(3);
  expect(screen.getAllByText("control")).toHaveLength(2);
  expect(screen.getByText("view")).toBeTruthy();
  const time = screen.getByTitle(new Date(timestampMs).toLocaleString());
  expect(time.textContent).toBe("2 min ago");
});
