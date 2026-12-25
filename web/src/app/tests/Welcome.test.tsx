import { Welcome } from "@/app/Welcome";
import { welcomeOpen } from "@/app/welcomeSeen";
import { MANUAL_BRIEF, saveAgentSettings } from "@/features/agents";
import { DEFAULT_AGENT_SETTINGS } from "@/features/agents/lib/profiles";
import { hostBuiltins } from "@/features/agents/tests/hostAgents";
import { paletteActions } from "@/features/palette/actions";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ found: [] as string[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (name: string, args: { command?: string }) => {
    if (name === "agent_command_available")
      return args.command === "npm" || host.found.includes(args.command ?? "");
    return false;
  }),
}));
vi.mock("@/core/commands", () => ({
  commands: { settingsUpdate: vi.fn().mockResolvedValue(0) },
}));
vi.mock("@/core/state", () => ({ useTopic: () => ({}) }));

let now = Date.now();
beforeEach(() => {
  // Past the availability cache of the test before.
  now += 60_000;
  vi.useFakeTimers({ toFake: ["Date"], now });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("opens only for a host that has not seen it, and stays closed where it was closed", () => {
  expect(welcomeOpen(undefined, null, false)).toBe(false); // settings not here yet
  expect(welcomeOpen({ welcomeSeen: false, revision: 0 }, null, false)).toBe(true);
  expect(welcomeOpen({ welcomeSeen: true, revision: 3 }, null, false)).toBe(false);
  // Closed here; the host has not answered, or refused.
  expect(welcomeOpen({ welcomeSeen: false, revision: 3 }, 3, false)).toBe(false);
  // Asked for again after it was closed at revision 3.
  expect(welcomeOpen({ welcomeSeen: false, revision: 5 }, 3, false)).toBe(true);
  // Never over an agent that asks for a decision.
  expect(welcomeOpen({ welcomeSeen: false, revision: 0 }, null, true)).toBe(false);
});

it("lists each built-in agent as found or with Install, and no agent the person added", async () => {
  host.found = ["claude"];
  saveAgentSettings({
    ...DEFAULT_AGENT_SETTINGS,
    builtins: hostBuiltins,
    custom: [
      {
        id: "custom-mine",
        label: "Mine",
        command: "mine",
        enabled: true,
        integration: null,
        icon: "agent",
        brief: MANUAL_BRIEF,
        modelFlag: null,
      },
    ],
  });
  const close = vi.fn();
  render(() => <Welcome onClose={close} />);
  const dialog = await screen.findByRole("dialog");
  const rows = within(dialog).getAllByRole("listitem");
  expect(rows.map((row) => row.textContent)).toHaveLength(hostBuiltins.length);
  expect(within(dialog).queryByText("Mine")).toBeNull();

  const row = (label: string) => {
    const found = rows.find((item) => item.textContent?.startsWith(label));
    if (!found) throw new Error(`no row for ${label}`);
    return found;
  };
  await waitFor(() => expect(row("Claude").textContent).toContain("Found"));
  expect(within(row("Claude")).queryByRole("button")).toBeNull();
  await waitFor(() =>
    expect(row("Codex").textContent).toContain("Not found"),
  );
  await within(row("Codex")).findByRole("button", {
    name: "Install Codex",
  });

  expect(within(dialog).getAllByRole("button", { name: /^(?!Install )/ })).toHaveLength(1);
  // A terminal that starts underneath takes the focus; the dialog takes it back.
  const terminal = document.body.appendChild(document.createElement("textarea"));
  terminal.focus();
  expect(document.activeElement?.textContent).toBe("Done");
  terminal.remove();

  fireEvent.click(within(dialog).getByRole("button", { name: "Done" }));
  expect(close).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(close).toHaveBeenCalledTimes(2);
});

it("has one palette entry that asks for the dialog again", () => {
  const checkAgents = vi.fn();
  const entry = paletteActions({
    handlers: {},
    shortcut: () => "",
    openShortcuts: vi.fn(),
    openGit: vi.fn(),
    newSpace: vi.fn(),
    switchSpace: vi.fn(),
    switchTab: vi.fn(),
    spaces: [],
    tabs: [],
    root: null,
    searchable: false,
    joinable: false,
    checkAgents,
  }).filter((action) => action.title === "Check agents");
  expect(entry).toHaveLength(1);
  entry[0].run?.();
  expect(checkAgents).toHaveBeenCalledOnce();
});
