import { describe, expect, it, vi } from "vitest";
import { displayAgent } from "../../lib/format";

vi.mock("../../lib/agentStore", () => ({
  agentSettings: () => ({
    custom: [{ id: "custom-5a3i2f3v2v0p", label: "Command Code" }],
  }),
}));

describe("displayAgent", () => {
  it("maps known agent ids to their display labels", () => {
    expect(displayAgent("claude")).toBe("Claude Code");
    expect(displayAgent("codex")).toBe("Codex");
    expect(displayAgent("pi")).toBe("Pi");
  });

  it("looks the label up case-insensitively", () => {
    expect(displayAgent("CLAUDE")).toBe("Claude Code");
    expect(displayAgent("gEmInI")).toBe("Gemini");
  });

  it("capitalizes an unknown agent id", () => {
    expect(displayAgent("foobar")).toBe("Foobar");
  });

  it("shows a custom agent's label and never its id", () => {
    expect(displayAgent("custom-5a3i2f3v2v0p")).toBe("Command Code");
    expect(displayAgent("custom-removed")).toBe("Agent");
  });

  it("falls back to 'Agent' for an empty id", () => {
    expect(displayAgent("")).toBe("Agent");
  });
});
