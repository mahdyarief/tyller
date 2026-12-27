import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  CLAUDE_NOTICE,
  IMPORT_LINE,
  importsAgents,
  RULES_TEMPLATE,
  type RulesPlace,
  withCoordinatorRules,
} from "../rules";
import WorkerPanel, {
  type Team,
  type WorkerRequest,
  type WorkerResult,
} from "../WorkerPanel";

/** A folder in memory: text, or a link to another path. */
const disk = vi.hoisted(() => ({
  files: new Map<string, string | { link: string }>(),
  before: undefined as
    | ((name: string, path: string) => unknown)
    | undefined,
  calls: [] as string[],
}));
const real = (path: string): string => {
  const entry = disk.files.get(path);
  if (typeof entry === "object") return real(entry.link);
  if (entry === undefined && path !== "/w") throw new Error("not found");
  return path;
};
const step = async (name: string, path: string) => {
  disk.calls.push(`${name} ${path}`);
  return disk.before?.(name, path);
};
vi.mock("@/core/state", () => ({ useStateStreamToken: () => () => undefined, useTopic: () => ({ value: undefined }) }));
vi.mock("@/features/agents", () => ({
  agentSettings: () => undefined,
  enabledAgentProfiles: () => [],
}));
vi.mock("@/core/commands", async (original) => ({
  ...(await original<object>()),
  commands: {
    fsReadDir: async (root: string) => {
      await step("list", root);
      return [...disk.files].map(([path, entry]) => ({
        name: path.slice(3),
        kind: typeof entry === "object" ? "symlink" : "file",
      }));
    },
    fsCanonicalize: async (path: string) => real(path),
  },
}));
vi.mock("@/core/editorBindings", () => ({
  commands: {
    fsReadEditorFile: async (path: string) => {
      await step("read", path);
      const content = disk.files.get(real(path)) as string;
      return {
        file: { kind: "text", content },
        version: { hash: content, size: content.length },
      };
    },
    fsSaveFileAs: async (path: string, root: string, content: string) => {
      await step("create", path);
      expect(root).toBe("/w");
      if (disk.files.has(path)) throw "File exists (os error 17)";
      disk.files.set(path, content);
    },
    fsSaveEditorFile: async (
      path: string,
      content: string,
      expected: { hash: string },
    ) => {
      await step("save", path);
      if (disk.files.get(path) !== expected.hash) return { kind: "changed" };
      disk.files.set(path, content);
      return { kind: "saved" };
    },
  },
}));

const A = "/w/AGENTS.md";
const C = "/w/CLAUDE.md";
let boots = 0;
beforeEach(() => {
  disk.files.clear();
  disk.before = undefined;
  disk.calls.length = 0;
});
afterEach(cleanup);
const settle = async () => {
  await new Promise((resolve) => setTimeout(resolve, 5));
  flush();
};

async function mount(
  place: Partial<RulesPlace> = {},
  options: { team?: Team; barInPanel?: boolean } = {},
) {
  const onOpenFile = vi.fn();
  const close = vi.fn();
  let team = options.team;
  const send = vi.fn(async (r: WorkerRequest): Promise<WorkerResult> => {
    if (r.kind === "saveSettings") team = r.team;
    return { runs: [], canManage: true, canStart: true, mcp: true, team };
  });
  const view = render(() => (
    <WorkerPanel
      spaceId="A"
      name="A"
      activationEpoch={1}
      bootId={`rules-${++boots}`}
      send={send}
      focus={vi.fn()}
      close={close}
      onOpenFile={onOpenFile}
      barInPanel={options.barInPanel}
      rules={{ root: "/w", env: { kind: "local" }, canWrite: true, ...place }}
    />
  ));
  flush();
  await settle();
  const press = async (name: string) => {
    fireEvent.click(view.getByRole("button", { name }));
    await settle();
  };
  return { view, press, onOpenFile, close, send, team: () => team };
}

it("opens AGENTS.md at once, also when no coordinator runs", async () => {
  disk.files.set(A, "# Mine");
  const { view, press, onOpenFile } = await mount({ root: "/w/" });
  await press("Rules");
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(A);
  expect(view.queryByText(CLAUDE_NOTICE)).toBeNull();
  expect(disk.files.size).toBe(1);
});

it("names both files first and creates them only after Create", async () => {
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  const text = view.getByRole("group", { name: "Rules file" }).textContent;
  expect(text).toContain("AGENTS.md");
  expect(text).toContain("CLAUDE.md");
  expect(disk.files.size).toBe(0);
  await press("Create");
  expect(disk.files.get(A)).toBe(RULES_TEMPLATE);
  expect(disk.files.get(C)).toBe("@AGENTS.md\n");
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(A);
});

it("does not overwrite a file that appeared before Create", async () => {
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  disk.files.set(A, "theirs");
  await press("Create");
  expect(view.getByRole("alert").textContent).toContain(
    "AGENTS.md was not created",
  );
  expect(disk.files.get(A)).toBe("theirs");
  expect(disk.files.has(C)).toBe(false);
  expect(onOpenFile).not.toHaveBeenCalled();
});

it("says so when only CLAUDE.md could not be created", async () => {
  const { view, press } = await mount();
  await press("Rules");
  disk.files.set(C, "theirs");
  await press("Create");
  expect(view.getByRole("alert").textContent).toContain(
    "AGENTS.md is created, but CLAUDE.md is not",
  );
  expect(disk.files.get(C)).toBe("theirs");
});

it("shares CLAUDE.md unchanged, and changes it only after reading AGENTS.md back", async () => {
  const text = "# Old\r\n\r\nKeep  this\t\n";
  disk.files.set(C, text);
  const { press, onOpenFile } = await mount();
  await press("Rules");
  expect(disk.files.size).toBe(1);
  disk.calls.length = 0;
  await press("Share with all agents");
  expect(disk.files.get(A)).toBe(text);
  expect(disk.files.get(C)).toBe(IMPORT_LINE);
  expect(disk.calls.filter((call) => !call.startsWith("list"))).toEqual([
    `read ${C}`,
    `create ${A}`,
    `read ${A}`,
    `save ${C}`,
  ]);
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(A);
});

it("only opens CLAUDE.md when asked to", async () => {
  disk.files.set(C, "old");
  const { press, onOpenFile } = await mount();
  await press("Rules");
  await press("Open CLAUDE.md");
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(C);
  expect([...disk.files]).toEqual([[C, "old"]]);
});

it.each<[string, (name: string, path: string) => unknown]>([
  [
    "the write of AGENTS.md fails",
    (name) => {
      if (name === "create") throw new Error("No space left on device (os error 28)");
    },
  ],
  [
    "AGENTS.md reads back different",
    (name, path) => {
      if (name === "read" && path === A) disk.files.set(A, "cut");
    },
  ],
  [
    "AGENTS.md cannot be read back",
    (name, path) => {
      if (name === "read" && path === A) throw new Error("gone");
    },
  ],
  [
    "the write of CLAUDE.md fails",
    (name) => {
      if (name === "save") throw new Error("read-only");
    },
  ],
])("keeps CLAUDE.md as it was when %s", async (_name, before) => {
  disk.files.set(C, "old");
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  disk.before = before;
  await press("Share with all agents");
  expect(view.getByRole("alert").textContent).toContain(
    "CLAUDE.md stays as it is",
  );
  expect(disk.files.get(C)).toBe("old");
  expect(onOpenFile).not.toHaveBeenCalled();
});

it("does not touch a CLAUDE.md that changed since it was read", async () => {
  disk.files.set(C, "old");
  const { view, press } = await mount();
  await press("Rules");
  disk.files.set(C, "newer");
  await press("Share with all agents");
  expect(view.getByRole("alert").textContent).toContain("changed meanwhile");
  expect([...disk.files]).toEqual([[C, "newer"]]);
  cleanup();

  // It changes at the last moment, after AGENTS.md was written.
  disk.files.set(C, "old");
  const late = await mount();
  await late.press("Rules");
  disk.before = (name) => {
    if (name === "save") disk.files.set(C, "newest");
  };
  await late.press("Share with all agents");
  expect(late.view.getByRole("alert").textContent).toContain(
    "changed meanwhile",
  );
  expect(disk.files.get(C)).toBe("newest");
});

it("does not replace a CLAUDE.md that became a link", async () => {
  disk.files.set(C, "old");
  const { view, press } = await mount();
  await press("Rules");
  disk.before = (name) => {
    if (name === "create") disk.files.set(C, { link: "/w/other.md" });
  };
  await press("Share with all agents");
  expect(view.getByRole("alert")).toBeTruthy();
  expect(disk.files.get(C)).toEqual({ link: "/w/other.md" });
});

it("offers no share for a linked CLAUDE.md and does not follow it out of the folder", async () => {
  disk.files.set(C, { link: "/home/me/CLAUDE.md" });
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  expect(view.queryByRole("button", { name: "Share with all agents" })).toBeNull();
  disk.files.set("/home/me/CLAUDE.md", "private");
  await press("Open CLAUDE.md");
  expect(view.getByRole("alert").textContent).toContain("outside this folder");
  expect(onOpenFile).not.toHaveBeenCalled();
});

it("does not open an AGENTS.md that links out of the folder", async () => {
  disk.files.set("/w2/AGENTS.md", "private");
  disk.files.set(A, { link: "/w2/AGENTS.md" });
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  expect(view.getByRole("alert").textContent).toContain("outside this folder");
  expect(onOpenFile).not.toHaveBeenCalled();
});

it("creates only AGENTS.md when CLAUDE.md already imports it", async () => {
  disk.files.set(C, "See @AGENTS.md\n");
  const { view, press } = await mount();
  await press("Rules");
  expect(view.queryByRole("button", { name: "Share with all agents" })).toBeNull();
  await press("Create");
  expect(disk.files.get(A)).toBe(RULES_TEMPLATE);
  expect(disk.files.get(C)).toBe("See @AGENTS.md\n");
});

it("opens AGENTS.md and says that Claude reads the other file", async () => {
  disk.files.set(A, "rules");
  disk.files.set(C, "own");
  const { view, press, onOpenFile } = await mount();
  await press("Rules");
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(A);
  expect(view.getByText(CLAUDE_NOTICE)).toBeTruthy();
  disk.files.set(C, IMPORT_LINE);
  await press("Rules");
  expect(view.queryByText(CLAUDE_NOTICE)).toBeNull();
  disk.files.set(C, { link: A });
  await press("Rules");
  expect(view.queryByText(CLAUDE_NOTICE)).toBeNull();
});

it("shows that line before a covering panel closes", async () => {
  disk.files.set(A, "rules");
  disk.files.set(C, "own");
  const { view, press, onOpenFile, close } = await mount(
    {},
    { barInPanel: true },
  );
  await press("Rules");
  expect(view.getByText(CLAUDE_NOTICE)).toBeTruthy();
  expect(close).not.toHaveBeenCalled();
  await press("Open AGENTS.md");
  expect(close).toHaveBeenCalledOnce();
  expect(onOpenFile).toHaveBeenCalledExactlyOnceWith(A);
});

it("lets a read-only device read, without create or share", async () => {
  const { view, press, onOpenFile } = await mount({ canWrite: false });
  await press("Rules");
  expect(view.getByText("This folder has no AGENTS.md yet.")).toBeTruthy();
  expect(view.queryByRole("button", { name: "Create" })).toBeNull();
  disk.files.set(C, "old");
  await press("Rules");
  expect(onOpenFile).toHaveBeenLastCalledWith(C);
  expect(view.queryByRole("button", { name: "Share with all agents" })).toBeNull();
  disk.files.set(A, "rules");
  await press("Rules");
  expect(onOpenFile).toHaveBeenLastCalledWith(A);
});

it.each([
  [{ root: null }, "This Space has no folder"],
  [
    { env: { kind: "ssh", host: "box" }, blocked: "SSH host box is not connected" },
    "SSH host box is not connected",
  ],
] as [Partial<RulesPlace>, string][])(
  "is disabled with its reason: %o",
  async (place, reason) => {
    const { view } = await mount(place);
    const button = view.getByRole("button", { name: "Rules" });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByText(reason).id).toBe(
      button.getAttribute("aria-describedby"),
    );
  },
);

const team: Team = {
  revision: 2,
  instructions: "",
  skills: [],
  shared: [],
  roles: [],
  mcp: true,
  coordinator: { model: "opus", instructions: "Split it." },
};

it("moves a stored start text to the rules, and clears it only after the write", async () => {
  disk.files.set(A, RULES_TEMPLATE);
  const { view, press, team: stored } = await mount({}, { team });
  await press("Coordinator settings");
  expect(view.getByText("Split it.")).toBeTruthy();
  disk.before = (name) => {
    if (name === "save") throw new Error("No space left on device (os error 28)");
  };
  await press("Move to rules");
  expect(view.getByRole("alert").textContent).toContain("The start text stays here");
  expect(stored()?.coordinator?.instructions).toBe("Split it.");
  expect(view.getByText("Split it.")).toBeTruthy();

  disk.before = undefined;
  await press("Move to rules");
  expect(disk.files.get(A)).toContain("## For the coordinator\n\nSplit it.\n");
  await waitFor(() =>
    expect(stored()?.coordinator).toEqual({
      model: "opus",
      instructions: undefined,
    }),
  );
  expect(view.queryByText("Split it.")).toBeNull();
  expect(view.queryByRole("button", { name: "Move to rules" })).toBeNull();
});

it("keeps the start text when there is no AGENTS.md", async () => {
  const { view, press, team: stored } = await mount({}, { team });
  await press("Coordinator settings");
  await press("Move to rules");
  expect(view.getByRole("alert").textContent).toContain("no AGENTS.md yet");
  expect(stored()?.coordinator?.instructions).toBe("Split it.");
});

it("shows nothing about a start text when none is stored", async () => {
  const { view, press } = await mount(
    {},
    { team: { ...team, coordinator: { model: "opus", instructions: " " } } },
  );
  await press("Coordinator settings");
  expect(view.queryByRole("button", { name: "Move to rules" })).toBeNull();
  expect(view.queryByText(/Start text/)).toBeNull();
});

it("puts the text under the coordinator heading once", () => {
  const added = withCoordinatorRules("# R\r\n\r\n## For the coordinator\r\n\r\n- a\r\n", "x\ny");
  expect(added).toBe(
    "# R\r\n\r\n## For the coordinator\r\n\r\nx\r\ny\r\n\r\n- a\r\n",
  );
  expect(withCoordinatorRules(added, "x\ny")).toBe(added);
  expect(withCoordinatorRules("# R", "x")).toBe(
    "# R\n\n## For the coordinator\n\nx\n",
  );
  // A short text inside another word is not there yet.
  expect(withCoordinatorRules("Good\n", "Go")).toContain("\nGo\n");
});

it("knows an import from a mention", () => {
  expect(importsAgents("a\n@AGENTS.md\n")).toBe(true);
  expect(importsAgents("Read @./AGENTS.md.")).toBe(true);
  expect(importsAgents("see AGENTS.md")).toBe(false);
  expect(importsAgents("`@AGENTS.md`")).toBe(false);
  expect(importsAgents("@AGENTS.md.bak")).toBe(false);
});
