import type { AgentEntity_Serialize, Tab_Serialize } from "@/core/commands";
import {
  activeResumeRows,
  isResumableHistory,
  type ResumeHistoryEntry,
  resumeGroups,
  savedSessions,
} from "@/features/palette/lib/resumeSearch";
import type { DetachedShell } from "@/features/terminal/lib/host";
import { describe, expect, it } from "vitest";

const tabs = [1, 2, 3].map((id) => ({
  id,
  title: `Tab ${id}`,
  kind: "terminal",
  private: id === 3,
})) as Tab_Serialize[];

const entities = {
  a: {
    tabId: 1,
    leafId: 7,
    session: {
      agent: "claude",
      sessionId: "live-session",
      state: "working",
    },
  },
  b: {
    tabId: 3,
    leafId: 9,
    session: {
      agent: "codex",
      sessionId: "private-session",
      state: "working",
    },
  },
} as unknown as Record<string, AgentEntity_Serialize>;

const shell = (overrides: Partial<DetachedShell> = {}): DetachedShell => ({
  id: 4,
  cwd: "/work/app",
  title: "claude",
  agent: "claude",
  startedMs: 1_700_000_000_000,
  activity: "running",
  instance: "host-a",
  ...overrides,
});

const history = (
  overrides: Partial<ResumeHistoryEntry> = {},
): ResumeHistoryEntry => ({
  agent: "claude",
  sessionId: "hist-1",
  title: "Fix login",
  cwd: "/work/app",
  ...overrides,
});

describe("activeResumeRows", () => {
  it("lists only non-private live sessions and attaches provider identity", () => {
    const rows = activeResumeRows("here", tabs, entities, undefined);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({
      tabId: 1,
      leafId: 7,
      key: "active:1:7",
      sessionKey: "claude:live-session",
    });
  });
});

describe("resumeGroups", () => {
  const base = {
    spaceId: "here",
    tabs,
    entities,
    detached: [shell()],
    history: [history()],
  };

  it("searches all three kinds and labels them apart", () => {
    const all = resumeGroups("", base);
    expect(all.active).toHaveLength(1);
    expect(all.detached).toHaveLength(1);
    expect(all.history.map((entry) => entry.sessionId)).toEqual(["hist-1"]);
    expect(resumeGroups("app", base).detached).toHaveLength(1);
    expect(resumeGroups("live", base).active).toHaveLength(1);
    expect(resumeGroups("fix login", base).history).toHaveLength(1);
    expect(resumeGroups("nope", base)).toEqual({
      active: [],
      detached: [],
      history: [],
    });
  });

  it("never offers a second shell for a live, private, unsafe, or duplicate history identity", () => {
    const groups = resumeGroups("", {
      ...base,
      history: [
        history({ sessionId: "live-session" }),
        history({ sessionId: "private-session", private: true }),
        history({ sessionId: "a; rm -rf /" }),
        history({ agent: "shell", sessionId: "hist-x" }),
        history({ sessionId: "hist-1" }),
        history({ sessionId: "hist-1" }),
        history({ sessionId: "hist-2" }),
      ],
    });
    expect(groups.history.map((entry) => entry.sessionId)).toEqual([
      "hist-1",
      "hist-2",
    ]);
  });

  it("hides reattached and malformed detached shells", () => {
    const reattached = new Set(["host-a:4:1700000000000"]);
    expect(
      resumeGroups("", {
        ...base,
        detached: [
          shell(),
          shell({ id: 5, instance: "" }),
          shell({ id: 6, startedMs: -1 }),
          shell({ id: 7, title: "codex", instance: "host-b" }),
        ],
        reattached,
      }).detached.map((entry) => entry.id),
    ).toEqual([7]);
  });

  it("caps history at ten rows after filtering", () => {
    const historyRows = Array.from({ length: 20 }, (_, index) =>
      history({ sessionId: `hist-${index}`, title: "same" }),
    );
    expect(
      resumeGroups("same", { ...base, history: historyRows }).history,
    ).toHaveLength(10);
  });
});

describe("isResumableHistory", () => {
  it("accepts supported provider ids and rejects shell-shaped ids", () => {
    expect(
      isResumableHistory(history({ agent: "codex", sessionId: "abc-1" })),
    ).toBe(true);
    for (const agent of ["openclaude", "commandcode", "kilo"])
      expect(isResumableHistory(history({ agent }))).toBe(true);
    expect(isResumableHistory(history({ sessionId: "--resume" }))).toBe(false);
    expect(isResumableHistory(history({ sessionId: "a b" }))).toBe(false);
    expect(isResumableHistory(history({ agent: "shell" }))).toBe(false);
    expect(isResumableHistory(history({ private: true }))).toBe(false);
  });
});

describe("savedSessions", () => {
  const coldTab = (
    id: number,
    overrides: Record<string, unknown> = {},
  ) =>
    ({
      id,
      title: `Tab ${id}`,
      kind: "terminal",
      cold: true,
      private: false,
      tree: {
        kind: "leaf",
        id: id * 10,
        ptyId: null,
        session: { agent: "codex", sessionId: `hist-${id}` },
      },
      ...overrides,
    }) as unknown as Tab_Serialize;

  it("offers a cold restored leaf as a history row bound to its tab and leaf", () => {
    expect(savedSessions([coldTab(2)])).toEqual([
      {
        agent: "codex",
        sessionId: "hist-2",
        title: "Tab 2",
        tabId: 2,
        leafId: 20,
      },
    ]);
  });

  it("skips private tabs, live panes, unsupported providers, and duplicates", () => {
    const rows = savedSessions([
      coldTab(1, { private: true }),
      // A warm tab or a live pty is already running: never resume a second shell.
      coldTab(2, { cold: false }),
      coldTab(3, {
        tree: {
          kind: "leaf",
          id: 30,
          ptyId: 77,
          session: { agent: "codex", sessionId: "hist-3" },
        },
      }),
      coldTab(4, {
        tree: {
          kind: "leaf",
          id: 40,
          ptyId: null,
          session: { agent: "shell", sessionId: "hist-4" },
        },
      }),
      coldTab(5),
      // Same identity as the live leaf in tab 3: history must not duplicate it.
      coldTab(6, {
        tree: {
          kind: "leaf",
          id: 60,
          ptyId: null,
          session: { agent: "codex", sessionId: "hist-3" },
        },
      }),
    ]);
    expect(rows.map((row) => row.sessionId)).toEqual(["hist-5"]);
  });
});
