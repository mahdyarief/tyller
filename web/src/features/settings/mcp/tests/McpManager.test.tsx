import type { AgentSettings } from "@/features/agents";
import {
  cleanup,
  fireEvent as rawEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { McpManager } from "../McpManager";
import { parseTool, replaceFields, type ToolConfig, toolRows } from "../tools";

const flushHandler = <T extends (...args: never[]) => unknown>(fn: T) =>
  ((...args: Parameters<T>) => {
    fn(...args);
    flush();
  }) as T;
const fireEvent = {
  click: flushHandler(rawEvent.click),
  change: flushHandler(rawEvent.change),
  input: flushHandler(rawEvent.input),
};

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  found: ["claude", "codex", "freebuff"],
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@/features/agents", async (original) => {
  const real = await original<typeof import("@/features/agents")>();
  const builtin = (id: string, command = id) => ({
    id,
    command,
    brief: real.MANUAL_BRIEF,
    modelFlag: null,
  });
  const settings = {
    ...real.DEFAULT_AGENT_SETTINGS,
    builtins: [
      builtin("claude"),
      builtin("codex"),
      builtin("antigravity", "agy"),
      builtin("pi"),
      builtin("opencode"),
      builtin("freebuff"),
    ],
    custom: [
      {
        id: "custom-abcd",
        label: "Work Claude",
        command: "claude-work",
        enabled: true,
        integration: "claude",
        icon: "claude",
        brief: real.MANUAL_BRIEF,
        modelFlag: null,
      },
    ],
  } as unknown as AgentSettings;
  return {
    ...real,
    agentSettings: () => settings,
    connectAgentSettings: () => {},
    checkAgentCommand: async (command: string) =>
      bridge.found.includes(command),
  };
});

const FILES = [
  ["claude", ".mcp.json"],
  ["codex", ".codex/config.toml"],
  ["antigravity", ".agents/mcp_config.json"],
  ["freebuff", ".agents/mcp.json"],
  ["opencode", "opencode.json"],
];
type Servers = Record<string, Record<string, unknown>>;
function config(
  servers: Record<string, Servers> = {},
  more: Partial<ToolConfig> = {},
): ToolConfig {
  return {
    v: 2,
    files: FILES.map(([agent, file]) => ({
      agent,
      file,
      revision: `${agent}-1`,
      capabilities: {
        transports: agent === "freebuff" ? ["stdio"] : ["stdio", "http"],
      },
      servers: servers[agent] ?? {},
    })),
    home: false,
    headless: false,
    ...more,
  };
}

const files = {
  command: "node",
  group: 1,
  present: ["command", "args", "env"],
  transport: "stdio",
};
let onDisk: ToolConfig;
let refuse: string[];
beforeEach(() => {
  onDisk = config();
  refuse = [];
  // Without this a closed dialog stays for its closing animation.
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("reduced-motion"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  bridge.invoke.mockImplementation(async (command: string) => {
    if (command === "mcp_config_diagnostics") return [];
    if (command === "mcp_config_save" && refuse.length)
      throw new Error(refuse.shift());
    return onDisk;
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

const saves = () =>
  bridge.invoke.mock.calls
    .filter(([command]) => command === "mcp_config_save")
    .map(([, args]) => args.changes);
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const box = (name: string) =>
  screen.getByRole<HTMLInputElement>("checkbox", { name });

async function open(root = "/work/repo") {
  const view = render(() => <McpManager spaceId={root} />);
  await vi.waitFor(() =>
    expect(button("Add tool").hasAttribute("disabled")).toBe(false),
  );
  return view;
}
async function pick(name: RegExp) {
  fireEvent.click(button("Add tool"));
  fireEvent.click(await screen.findByRole("button", { name }));
  await screen.findByText("Agents that get it");
  await vi.waitFor(() => expect(box("Codex").checked).toBe(true));
}
async function menu(row: string, action: string) {
  fireEvent.click(button(`More for ${row}`));
  fireEvent.click(await screen.findByRole("menuitem", { name: action }));
  await screen.findByRole("dialog");
}
const type = (label: string, value: string) => {
  const field = screen.getByLabelText(label);
  fireEvent.input(field, { target: { value } });
  fireEvent.change(field, { target: { value } });
};

it("says what it is and shows equal tools of several agents as one row", async () => {
  onDisk = config({
    claude: { files, docs: { url: "https://a.test", group: 2 } },
    codex: { files },
    opencode: { docs: { url: "https://b.test", group: 3 } },
  });
  await open();
  expect(screen.getByText(/library documentation/)).toBeTruthy();
  expect(screen.getByText(/needs nothing here/)).toBeTruthy();
  const rows = within(screen.getByLabelText("Extra tools")).getAllByRole(
    "listitem",
  );
  expect(rows).toHaveLength(2);
  const shared = rows.find((row) => row.textContent?.includes("files"));
  expect(
    within(shared as HTMLElement)
      .getAllByRole("img")
      .map((icon) => icon.getAttribute("aria-label")),
  ).toEqual(["Claude, Work Claude", "Codex"]);
});

it("adds a preset to the agents that are on this computer", async () => {
  await open();
  await pick(/Library docs/);
  expect(box("Claude, Work Claude").checked).toBe(true);
  expect(box("Freebuff").checked).toBe(true);
  expect(box("OpenCode").checked).toBe(false);
  expect(box("Pi").disabled).toBe(true);
  expect(
    screen.getByText("Tyller knows no project file for its tools"),
  ).toBeTruthy();
  expect(
    screen.getByText(
      "Adds context7 to .mcp.json, .codex/config.toml, .agents/mcp.json.",
    ),
  ).toBeTruthy();
  fireEvent.click(box("Codex"));
  fireEvent.click(button("Add"));
  await screen.findByText("Saved. Next:");
  expect(screen.getByText(/Claude asks once to approve/)).toBeTruthy();
  expect(saves()).toEqual([
    [
      {
        v: 2,
        agent: "claude",
        revision: "claude-1",
        set: {
          context7: {
            fields: replaceFields({ url: "https://mcp.context7.com/mcp" }),
          },
        },
      },
      {
        v: 2,
        agent: "freebuff",
        revision: "freebuff-1",
        set: {
          context7: {
            fields: replaceFields({
              command: "npx",
              args: ["-y", "@upstash/context7-mcp"],
            }),
          },
        },
      },
    ],
  ]);
  expect(screen.queryByText(/project you trust/)).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("starts a browser without a window where there is no screen", async () => {
  onDisk = config({}, { headless: true });
  await open();
  await pick(/Browser/);
  expect(box("Work without a window").checked).toBe(true);
  fireEvent.click(button("Add"));
  await screen.findByText("Saved. Next:");
  expect(screen.getByText(/project you trust/)).toBeTruthy();
  expect(saves()[0][0].set.playwright.fields.args.value).toEqual([
    "-y",
    "@playwright/mcp@latest",
    "--headless",
  ]);
  cleanup();
  onDisk = config();
  await open();
  await pick(/Browser/);
  expect(screen.queryByText("Work without a window")).toBeNull();
});

it("never replaces a tool of the same name when adding", async () => {
  onDisk = config({ claude: { playwright: files } });
  await open();
  await pick(/Browser/);
  expect(box("Claude, Work Claude").disabled).toBe(true);
  expect(screen.getByText(/Already has it/)).toBeTruthy();
  fireEvent.click(button("Add"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0].map((c: { agent: string }) => c.agent)).toEqual([
    "codex",
    "freebuff",
  ]);
});

it("adds a custom tool from the fields or from pasted JSON", async () => {
  await open();
  await pick(/Custom/);
  expect(button("Add").hasAttribute("disabled")).toBe(true);
  type("Name", "my tool");
  expect(screen.getByRole("alert").textContent).toContain("letters");
  type("Name", "search");
  fireEvent.click(screen.getByRole("radio", { name: "URL mode" }));
  type("Or its address (URL)", "https://s.test/mcp");
  expect(box("Freebuff").disabled).toBe(true);
  type(
    "Tool as JSON",
    '{"mcpServers": {"find": {"command": "node", "args": ["a b", "c"]}}}',
  );
  expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(
    "find",
  );
  expect(box("Freebuff").disabled).toBe(false);
  type("Environment (KEY=VALUE per line)", "KEY=$KEY\nMODE=a=b");
  fireEvent.click(button("Add"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0][0].set).toEqual({
    find: {
      fields: replaceFields({
        command: "node",
        args: ["a b", "c"],
        env: { KEY: "$KEY", MODE: "a=b" },
      }),
    },
  });
});

it("edits a shared row in every file and says what changes", async () => {
  onDisk = config({ claude: { files }, codex: { files } });
  await open();
  await menu("files", "Edit");
  expect(button("Save").hasAttribute("disabled")).toBe(true);
  type("Command", "deno");
  expect(
    screen.getByText("Changes command in .mcp.json, .codex/config.toml."),
  ).toBeTruthy();
  fireEvent.click(button("Save"));
  await screen.findByText("Saved. Next:");
  const set = { files: { fields: replaceFields({ command: "deno" }) } };
  expect(saves()).toEqual([
    [
      { v: 2, agent: "claude", revision: "claude-1", set },
      { v: 2, agent: "codex", revision: "codex-1", set },
    ],
  ]);
});

it("moves a tool between agents and removes it", async () => {
  const plain = { command: "node", timeout: 5 };
  onDisk = config({ claude: { plain, files } });
  await open();
  await menu("plain", "Agents");
  fireEvent.click(box("Claude, Work Claude"));
  fireEvent.click(box("OpenCode"));
  expect(screen.getByText("Adds plain to opencode.json.")).toBeTruthy();
  expect(screen.getByText("Removes plain from .mcp.json.")).toBeTruthy();
  fireEvent.click(button("Save"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0]).toEqual([
    { v: 2, agent: "claude", revision: "claude-1", remove: ["plain"] },
    {
      v: 2,
      agent: "opencode",
      revision: "opencode-1",
      set: {
        plain: {
          source: { agent: "claude", name: "plain", revision: "claude-1" },
        },
      },
    },
  ]);

  // The host resolves the source fields.
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await menu("files", "Agents");
  expect(box("Codex").disabled).toBe(false);
  fireEvent.click(button("Cancel"));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await menu("files", "Remove");
  fireEvent.click(button("Remove"));
  await vi.waitFor(() => expect(saves()).toHaveLength(2));
  expect(saves()[1]).toEqual([
    { v: 2, agent: "claude", revision: "claude-1", remove: ["files"] },
  ]);
});

it("reads the files again when one changed, and keeps what was typed", async () => {
  await open();
  await pick(/Custom/);
  type("Name", "search");
  type("Command", "node");
  refuse = ["stale revision: .mcp.json changed on disk"];
  onDisk.files[0].revision = "claude-2";
  onDisk = { ...onDisk, files: onDisk.files.map((file) => ({ ...file })) };
  fireEvent.click(button("Add"));
  await screen.findByText(/changed on disk meanwhile/);
  expect((screen.getByLabelText("Command") as HTMLInputElement).value).toBe(
    "node",
  );
  expect(button("Add").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Review updated files"));
  fireEvent.click(button("Add"));
  await vi.waitFor(() => expect(saves()).toHaveLength(2));
  expect(saves()[1][0].revision).toBe("claude-2");
});

it("names a file it cannot read and leaves that agent out", async () => {
  onDisk = config({ claude: { files } });
  onDisk.files[1] = {
    agent: "codex",
    file: ".codex/config.toml",
    error: ".codex/config.toml cannot be read: expected a value",
  };
  await open();
  expect(screen.getByRole("alert").textContent).toContain(".codex/config.toml");
  expect(screen.getByText("files")).toBeTruthy();
  fireEvent.click(button("Add tool"));
  fireEvent.click(await screen.findByRole("button", { name: /Browser/ }));
  expect((await screen.findByText(/Its file cannot be read/)) != null).toBe(
    true,
  );
  expect(box("Codex").disabled).toBe(true);
});

it("warns in a home folder and drops a late answer for another project", async () => {
  let late: (value: ToolConfig) => void = () => {};
  bridge.invoke.mockImplementationOnce(
    () => new Promise<ToolConfig>((resolve) => (late = resolve)),
  );
  onDisk = config({}, { home: true });
  const [root, setRoot] = createSignal("/work/one");
  render(() => <McpManager spaceId={root()} />);
  setRoot("/home/me");
  flush();
  await screen.findByText(/is your home folder/);
  late(config({ claude: { files } }));
  await Promise.resolve();
  flush();
  expect(screen.queryByText("files")).toBeNull();
});

it("reads one tool in the shapes documentation uses", () => {
  expect(parseTool('{"command": "a"}')).toEqual({ entry: { command: "a" } });
  expect(parseTool('{"env": {"A": "b"}}')).toEqual({
    entry: { env: { A: "b" } },
  });
  expect(parseTool('{"x": {"url": "u"}}')).toEqual({
    name: "x",
    entry: { url: "u" },
  });
  expect(parseTool('{"x": {}, "y": {}}')).toBe("Paste one tool at a time.");
  expect(parseTool("[]")).toContain("JSON object");
  expect(parseTool("{")).toContain("Invalid JSON");
  expect(toolRows([])).toEqual([]);
});

it("keeps parser input out of error messages", () => {
  expect(parseTool('{"command":"FAKE", bad')).toBe("Invalid JSON.");
});

it("uses only a host reference for a tool with hidden fields", async () => {
  onDisk = config({ claude: { files } });
  await open();
  await menu("files", "Agents");
  fireEvent.click(box("Codex"));
  fireEvent.click(button("Save"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0][0].set).toEqual({
    files: { source: { agent: "claude", name: "files", revision: "claude-1" } },
  });
  expect(JSON.stringify(saves())).not.toContain("********");
  expect(document.body.textContent).not.toContain("FAKE");
});

it("requires an explicit choice to retain Authorization", async () => {
  onDisk = config({
    claude: {
      docs: {
        url: "https://old.test",
        present: ["url", "headers"],
        transport: "http",
        group: 0,
      },
    },
  });
  await open();
  await menu("docs", "Edit");
  type("Or its address (URL)", "https://new.test");
  expect(box("Keep Authorization if the host changes").checked).toBe(false);
  fireEvent.click(box("Keep Authorization if the host changes"));
  fireEvent.click(button("Save"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0][0].set.docs.keepAuthorization).toBe(true);
});
it("sends the selected Space ID without a project path", async () => {
  await open("space-a");
  expect(bridge.invoke).toHaveBeenCalledWith("mcp_config_read", {
    spaceId: "space-a",
  });
});

it("matches diagnostics to the agent within each v2 variant", async () => {
  onDisk = config({
    claude: { docs: files },
    codex: { docs: { ...files, group: 2 } },
    opencode: { docs: { ...files, group: 2 } },
  });
  bridge.invoke.mockImplementation(async (command: string) =>
    command === "mcp_config_diagnostics"
      ? [
          {
            agent: "codex",
            name: "docs",
            status: "Missing",
            reason: "Executable not found.",
          },
        ]
      : onDisk,
  );
  await open("space-a");
  const warning = await screen.findByText("not found");
  expect(warning.title).toContain("codex");
  expect(warning.closest("li")?.textContent).toContain("docs");
  expect(
    warning.closest("li")?.querySelector('[aria-label="Codex"]'),
  ).toBeTruthy();
  expect(bridge.invoke).toHaveBeenCalledWith("mcp_config_diagnostics", {
    spaceId: "space-a",
  });
  fireEvent.click(button("Refresh checks"));
  await vi.waitFor(() =>
    expect(
      bridge.invoke.mock.calls.filter(
        ([cmd]) => cmd === "mcp_config_diagnostics",
      ),
    ).toHaveLength(2),
  );
});

it("prevents repeated submits and requires review after a partial save", async () => {
  await open();
  await pick(/Custom/);
  type("Name", "search");
  type("Command", "node");
  onDisk = {
    ...config({ claude: { search: files } }),
    results: [
      { agent: "claude", file: ".mcp.json", status: "saved" },
      { agent: "codex", file: ".codex/config.toml", status: "failed" },
    ],
  };
  const submit = button("Add");
  fireEvent.click(submit);
  fireEvent.click(submit);
  await screen.findByText("Review updated files");
  expect(saves()).toHaveLength(1);
  expect(button("Add").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Review updated files"));
  fireEvent.click(button("Add"));
  await vi.waitFor(() => expect(saves()).toHaveLength(2));
  expect(saves()[1].some((c: { agent: string }) => c.agent === "claude")).toBe(
    false,
  );
});

it("blocks a retry after a failed reload without echoing errors", async () => {
  await open();
  await pick(/Custom/);
  type("Name", "search");
  type("Command", "node");
  bridge.invoke.mockRejectedValue(new Error("FAKE"));
  fireEvent.click(button("Add"));
  await screen.findByRole("dialog");
  await vi.waitFor(() =>
    expect(document.body.textContent).toContain("Could not reload MCP files"),
  );
  expect(document.body.textContent).not.toContain("FAKE");
  expect(button("Review updated files").hasAttribute("disabled")).toBe(true);
});

it("compares hidden differences, cancels and copies only a revision-bound source", async () => {
  onDisk = config({
    claude: { files },
    codex: {
      files: {
        ...files,
        group: 2,
        differences: { 1: ["args", "env.KEY", "other"] },
      },
    },
  });
  onDisk.files[4].scope = "global";
  await open();
  fireEvent.click(button("Compare files"));
  await screen.findByText(/arguments differ/);
  expect(screen.getByText(/credentials differ/)).toBeTruthy();
  expect(screen.getByText(/a hidden option differs/)).toBeTruthy();
  expect(screen.getAllByText(/Credentials set separately/)).toHaveLength(2);
  const apply = "Apply to selected agents from Claude, Work Claude";
  fireEvent.click(button(apply));
  expect(box("Codex").disabled).toBe(false);
  fireEvent.click(box("OpenCode"));
  expect(button("Apply").hasAttribute("disabled")).toBe(true);
  fireEvent.click(box("Confirm global changes"));
  fireEvent.click(button("Cancel"));
  expect(saves()).toEqual([]);
  fireEvent.click(button("Compare files"));
  fireEvent.click(await screen.findByRole("button", { name: apply }));
  fireEvent.click(box("OpenCode"));
  fireEvent.click(box("Confirm global changes"));
  fireEvent.click(button("Apply"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0]).toEqual([
    {
      v: 2,
      agent: "opencode",
      revision: "opencode-1",
      allowGlobal: true,
      set: {
        files: {
          source: { agent: "claude", revision: "claude-1", name: "files" },
        },
      },
    },
  ]);
});

it("shows endpoint differences and blocks a command-only destination", async () => {
  const docs = {
    transport: "http",
    url: "https://a.test",
    group: 1,
    present: ["url"],
  };
  onDisk = config({
    claude: { docs },
    codex: {
      docs: {
        ...docs,
        url: "https://b.test",
        group: 2,
        differences: { 1: ["url"] },
      },
    },
  });
  await open();
  fireEvent.click(button("Compare docs"));
  await screen.findByText(/Different settings · endpoint/);
  fireEvent.click(button("Apply to selected agents from Codex"));
  expect(box("Freebuff").disabled).toBe(true);
  expect(screen.getByText(/Does not support http/)).toBeTruthy();
  expect(button("Apply").hasAttribute("disabled")).toBe(true);
});

it("retries a failed read without displaying the error payload", async () => {
  bridge.invoke.mockRejectedValueOnce(new Error("FAKE"));
  render(() => <McpManager spaceId="space-a" />);
  await screen.findByRole("alert");
  fireEvent.click(button("Retry"));
  await screen.findByText(/No tools yet/);
  expect(document.body.textContent).not.toContain("FAKE");
});

it("previews long arguments and rejects invalid URLs", async () => {
  await open();
  await pick(/Custom/);
  type("Name", "search");
  type("Command", "node");
  const long = "a".repeat(512);
  type("Arguments (one per line)", `  arg  \n\n${long}`);
  expect(screen.getByText(new RegExp(long))).toBeTruthy();
  fireEvent.click(screen.getByRole("radio", { name: "URL mode" }));
  type("Or its address (URL)", "https://user:FAKE@example.test");
  expect(button("Add").hasAttribute("disabled")).toBe(true);
  type("Or its address (URL)", "http://192.168.1.2/mcp");
  expect(button("Add").hasAttribute("disabled")).toBe(false);
});

it("requires separate confirmation before restoring a global file", async () => {
  onDisk = config(
    {},
    {
      results: [
        {
          agent: "codex",
          file: ".codex/config.toml",
          status: "saved",
          undo: { backup: "old", published: "new" },
        },
      ],
    },
  );
  onDisk.files[1].scope = "global";
  await open();
  await pick(/Browser/);
  fireEvent.click(box("Confirm global changes"));
  fireEvent.click(button("Add"));
  fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Undo global changes?" });
  expect(dialog.textContent).toContain(".codex/config.toml");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(saves()).toHaveLength(1);
  fireEvent.click(button("Undo"));
  fireEvent.click(await screen.findByRole("button", { name: "Undo changes" }));
  await vi.waitFor(() => expect(saves()).toHaveLength(2));
  expect(saves()[1]).toMatchObject({ agent: "codex", allowGlobal: true });
});

it("applies a variant over a global destination with both revisions", async () => {
  onDisk = config({
    claude: { files },
    codex: {
      files: { ...files, group: 2, differences: { 1: ["args"] }, other: true },
    },
  });
  onDisk.files[0].readers = ["claude", "openclaude", "commandcode"];
  onDisk.files[1].scope = "global";
  onDisk.files[1].capabilities = { transports: ["stdio", "http"] };
  await open("space-a");
  fireEvent.click(button("Compare files"));
  fireEvent.click(
    await screen.findByRole("button", {
      name: /Apply to selected agents from Claude/,
    }),
  );
  fireEvent.click(box("Codex"));
  expect(
    screen.getByText("Replaces files in .codex/config.toml."),
  ).toBeTruthy();
  expect(button("Apply").hasAttribute("disabled")).toBe(true);
  fireEvent.click(box("Confirm global changes"));
  fireEvent.click(button("Apply"));
  await vi.waitFor(() => expect(saves()).toHaveLength(1));
  expect(saves()[0]).toEqual([
    {
      v: 2,
      agent: "codex",
      revision: "codex-1",
      allowGlobal: true,
      set: {
        files: {
          replaceVariant: {
            agent: "claude",
            name: "files",
            revision: "claude-1",
          },
        },
      },
    },
  ]);
});

it("uses native transports and unsupported agent hints on the apply screen", async () => {
  const docs = {
    url: "https://example.test",
    transport: "sse",
    group: 1,
    present: ["url"],
  };
  onDisk = config(
    {
      claude: { docs },
      codex: {
        docs: {
          ...docs,
          group: 2,
          transport: "http",
          differences: { 1: ["transport"] },
        },
      },
    },
    {
      unsupported: [
        {
          agent: "pi",
          hint: "Check MCP support in the Pi terminal with pi --help.",
        },
      ],
    },
  );
  onDisk.files[1].capabilities = { transports: ["stdio", "http"] };
  onDisk.files[3].capabilities = { transports: ["stdio", "http", "sse"] };
  await open();
  fireEvent.click(button("Compare docs"));
  fireEvent.click(
    await screen.findByRole("button", {
      name: /Apply to selected agents from Claude/,
    }),
  );
  expect(box("Codex").disabled).toBe(true);
  expect(box("Freebuff").disabled).toBe(false);
  expect(screen.getByText(/config.toml.*Does not support sse/)).toBeTruthy();
  expect(screen.getByText(/Pi terminal with pi --help/)).toBeTruthy();
});
