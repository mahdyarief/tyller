import type { AgentEntity_Serialize, Tab_Serialize } from "@/core/commands";
import type { ResumeHistoryEntry } from "@/features/palette/lib/resumeSearch";
import ResumePalette from "@/features/palette/ResumePalette";
import type { DetachedShell } from "@/features/terminal/lib/host";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({
  detached: vi.fn(),
  reattach: vi.fn(),
}));
vi.mock("@/features/terminal/lib/host", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/features/terminal/lib/host")>();
  return {
    ...actual,
    hostDetached: host.detached,
    hostReattachDetached: host.reattach,
  };
});

const tabs = [1].map((id) => ({
  id,
  title: "Terminal",
  kind: "terminal",
  private: false,
})) as Tab_Serialize[];
const entities = {
  a: {
    tabId: 1,
    leafId: 7,
    session: { agent: "claude", sessionId: "live-1", state: "working" },
  },
} as unknown as Record<string, AgentEntity_Serialize>;
const shell: DetachedShell = {
  id: 4,
  cwd: "/work/app",
  title: "detached-claude",
  agent: "claude",
  startedMs: 1_700_000_000_000,
  activity: "running",
  instance: "host-a",
};
const history: ResumeHistoryEntry[] = [
  {
    agent: "codex",
    sessionId: "hist-1",
    title: "Fix login",
    cwd: "/work/app",
  },
  { agent: "claude", sessionId: "bad id; rm -rf /", title: "Unsafe" },
  { agent: "claude", sessionId: "private-1", private: true },
  { agent: "claude", sessionId: "live-1", title: "Live duplicate" },
];

beforeEach(() => {
  host.detached.mockResolvedValue([shell]);
  host.reattach.mockResolvedValue(55);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderPalette(
  overrides: Partial<Parameters<typeof ResumePalette>[0]> = {},
) {
  const props: Parameters<typeof ResumePalette>[0] = {
    spaceId: "here",
    tabs,
    entities,
    history,
    onOpenActive: vi.fn(),
    onResumeHistory: vi.fn(),
    onReattached: vi.fn(),
    onDismiss: vi.fn(),
    ...overrides,
  };
  const ui = render(() => <ResumePalette {...props} />);
  return { ui, props };
}

describe("ResumePalette", () => {
  it("shows active, detached, and history rows apart in one search result set", async () => {
    renderPalette();
    await waitFor(() =>
      expect(
        screen.getByRole("option", { name: /detached-claude/ }),
      ).toBeTruthy(),
    );
    expect(
      screen.getByRole("option", { name: /Claude Code · Terminal/ }),
    ).toBeTruthy();
    expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy();
    expect(screen.queryByRole("option", { name: /Unsafe/ })).toBeNull();
    expect(screen.queryByRole("option", { name: /private-1/ })).toBeNull();
    expect(screen.queryByRole("option", { name: /Live duplicate/ })).toBeNull();
    for (const heading of ["Active", "Detached", "History"])
      expect(screen.getByRole("group", { name: heading })).toBeTruthy();
    expect(screen.queryByText(/rm -rf/)).toBeNull();
  });

  it("filters all groups from the single search field", async () => {
    renderPalette();
    await waitFor(() =>
      expect(
        screen.getByRole("option", { name: /detached-claude/ }),
      ).toBeTruthy(),
    );
    const input = screen.getByRole("combobox", {
      name: "Search sessions to resume",
    });
    fireEvent.input(input, { target: { value: "fix login" } });
    await waitFor(() =>
      expect(
        screen.queryByRole("option", { name: /detached-claude/ }),
      ).toBeNull(),
    );
    expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy();
    expect(
      screen.queryByRole("option", { name: /Claude Code · Terminal/ }),
    ).toBeNull();
  });

  it("focuses an active session on Enter without touching the host or history", async () => {
    const { props } = renderPalette();
    await waitFor(() =>
      expect(
        screen.getByRole("option", { name: /detached-claude/ }),
      ).toBeTruthy(),
    );
    const input = screen.getByRole("combobox");
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(props.onOpenActive).toHaveBeenCalledWith(1, 7));
    expect(props.onDismiss).toHaveBeenCalled();
    expect(host.reattach).not.toHaveBeenCalled();
    expect(props.onResumeHistory).not.toHaveBeenCalled();
  });

  it("reattaches a detached shell once while in flight and hides it after success", async () => {
    let finish!: (value: number) => void;
    host.reattach.mockReturnValue(
      new Promise<number>((resolve) => {
        finish = resolve;
      }),
    );
    const { props } = renderPalette();
    await waitFor(() =>
      expect(
        screen.getByRole("option", { name: /detached-claude/ }),
      ).toBeTruthy(),
    );
    const detached = screen.getByRole("option", { name: /detached-claude/ });
    fireEvent.click(detached);
    fireEvent.click(detached);
    expect(host.reattach).toHaveBeenCalledTimes(1);
    expect(host.reattach).toHaveBeenCalledWith(shell, "here");
    finish(55);
    await waitFor(() =>
      expect(
        screen.queryByRole("option", { name: /detached-claude/ }),
      ).toBeNull(),
    );
    expect(props.onReattached).toHaveBeenCalledWith(55);
    expect(props.onDismiss).toHaveBeenCalled();
  });

  it("reports a failed reattach and keeps the shell retryable", async () => {
    host.reattach
      .mockRejectedValueOnce(new Error("shell expired"))
      .mockResolvedValueOnce(56);
    renderPalette();
    await waitFor(() =>
      expect(
        screen.getByRole("option", { name: /detached-claude/ }),
      ).toBeTruthy(),
    );
    const detached = screen.getByRole("option", { name: /detached-claude/ });
    fireEvent.click(detached);
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("shell expired"),
    );
    expect(
      screen.getByRole("option", { name: /detached-claude/ }),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("option", { name: /detached-claude/ }));
    await waitFor(() => expect(host.reattach).toHaveBeenCalledTimes(2));
  });

  it("resumes history by validated provider identity, never by history text", async () => {
    const onResumeHistory = vi.fn().mockResolvedValue(undefined);
    const { props } = renderPalette({ onResumeHistory });
    await waitFor(() =>
      expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("option", { name: /Fix login/ }));
    await waitFor(() =>
      expect(onResumeHistory).toHaveBeenCalledWith({
        agent: "codex",
        sessionId: "hist-1",
      }),
    );
    expect(onResumeHistory.mock.calls[0]).toHaveLength(1);
    expect("Fix login" in onResumeHistory.mock.calls[0][0]).toBe(false);
    expect(props.onDismiss).toHaveBeenCalled();
  });

  it("surfaces a history resume failure without executing anything else", async () => {
    const onResumeHistory = vi
      .fn()
      .mockRejectedValue(new Error("no such session"));
    renderPalette({ onResumeHistory });
    await waitFor(() =>
      expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("option", { name: /Fix login/ }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "no such session",
      ),
    );
    expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy();
  });

  it("opens a cold saved tab for a history row and never spawns a shell itself", async () => {
    const cold: Tab_Serialize[] = [
      {
        id: 42,
        title: "Fix login",
        kind: "terminal",
        cold: true,
        private: false,
        tree: {
          kind: "leaf",
          id: 9,
          session: { agent: "codex", sessionId: "hist-1" },
        },
      } as unknown as Tab_Serialize,
    ];
    const { props } = renderPalette({
      tabs: cold,
      entities: undefined,
      history: undefined,
      showHistory: true,
      onResumeHistory: undefined,
    });
    await waitFor(() =>
      expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy(),
    );
    const row = screen.getByRole("option", { name: /Fix login/ });
    fireEvent.click(row);
    // Second click while the first is in flight must not open a second shell.
    fireEvent.click(row);
    await waitFor(() => expect(props.onOpenActive).toHaveBeenCalledWith(42, 9));
    expect(props.onOpenActive).toHaveBeenCalledTimes(1);
    expect(host.reattach).not.toHaveBeenCalled();
  });

  it("refuses a history row whose saved session is gone", async () => {
    const { props } = renderPalette({
      tabs: [],
      entities: undefined,
      history: [{ agent: "codex", sessionId: "hist-1", title: "Fix login" }],
      showHistory: false,
      onResumeHistory: undefined,
    });
    await waitFor(() =>
      expect(screen.getByRole("option", { name: /Fix login/ })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("option", { name: /Fix login/ }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "Session no longer available",
      ),
    );
    expect(props.onOpenActive).not.toHaveBeenCalled();
    expect(host.reattach).not.toHaveBeenCalled();
  });
});
