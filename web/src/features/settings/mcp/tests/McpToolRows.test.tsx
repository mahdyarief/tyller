import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { McpManager } from "../McpManager";

vi.mock("@/features/agents", async (original) => ({
  ...(await original<typeof import("@/features/agents")>()),
  connectAgentSettings: () => {},
  resolveAgentProfiles: () => [],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string) => {
    if (command === "mcp_config_diagnostics") return [];
    const shared = {
      command: "node",
      group: 1,
      present: ["command", "args", "env"],
    };
    return {
      v: 2,
      home: true,
      files: [
        {
          agent: "claude",
          file: ".mcp.json",
          servers: {
            shared,
            local: { group: 2, present: ["args"] },
          },
        },
        {
          agent: "codex",
          file: ".codex/config.toml",
          scope: "global",
          servers: { shared, global: { command: "node", group: 3 } },
        },
      ],
    };
  },
}));

afterEach(cleanup);

it("uses the description style for the home notice and renders a plain local summary", async () => {
  render(() => <McpManager spaceId="space-a" />);
  const notice = await screen.findByText(/is your home folder/);
  expect(notice.className).toBe(
    screen.getByText(/library documentation/).className,
  );
  const summary = screen.getByText("Hidden · args hidden");
  expect(summary.closest("details")).toBeNull();
  expect(summary.closest("li")?.querySelector("summary")).toBeNull();
});

it("shows the source files for shared and global tools without repeating the summary", async () => {
  render(() => <McpManager spaceId="space-a" />);
  const summary = await screen.findByLabelText("Details for shared");
  expect(summary.textContent).toBe(
    "node · args, env hidden · Credentials set separately",
  );
  const details = summary.closest("details");
  expect(details).toBeInstanceOf(HTMLDetailsElement);
  summary.click();
  expect(details?.open).toBe(true);
  expect(
    [...(details?.querySelectorAll("p") ?? [])].map((p) => p.textContent),
  ).toEqual(["claude · .mcp.json", "codex · .codex/config.toml · global"]);
  expect(details?.textContent?.split(summary.textContent ?? "")).toHaveLength(
    2,
  );
  expect(
    screen.getByLabelText("Details for global").closest("details")?.textContent,
  ).toContain("codex · .codex/config.toml · global");
});
