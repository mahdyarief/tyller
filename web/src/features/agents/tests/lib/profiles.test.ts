// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  AUTO_BRIEF,
  BUILTIN_AGENTS,
  canAddCustomAgent,
  commandForWorkspace,
  DEFAULT_AGENT_SETTINGS as EMPTY_SETTINGS,
  enabledAgentProfiles,
  MANUAL_BRIEF,
  namesFreebuff,
  normalizeAgentSettings,
  resolveAgentProfiles,
  startsFreebuff,
  updateAgent,
} from "../../lib/profiles";
import { hostBuiltins } from "../hostAgents";

const DEFAULT_AGENT_SETTINGS = { ...EMPTY_SETTINGS, builtins: hostBuiltins };

describe("agent profiles", () => {
  it("shows every agent the host ships, by name", () => {
    expect(BUILTIN_AGENTS.map((b) => b.id)).toEqual(
      hostBuiltins.map((b) => b.id),
    );
    const profiles = resolveAgentProfiles(DEFAULT_AGENT_SETTINGS);
    expect(profiles[2]).toMatchObject({
      label: "Antigravity",
      command: "agy",
      brief: { kind: "flag", flag: "--prompt-interactive" },
      modelFlag: "--model",
    });
  });

  it("keeps only real changes to how a task is given", () => {
    const manual = updateAgent(DEFAULT_AGENT_SETTINGS, "claude", {
      brief: { kind: "manual" },
      modelFlag: null,
    });
    expect(manual.overrides.claude).toEqual({
      brief: { kind: "manual" },
      modelFlag: null,
    });
    const profile = resolveAgentProfiles(manual)[0];
    expect([profile.brief.kind, profile.modelFlag]).toEqual(["manual", null]);
    const back = updateAgent(manual, "claude", {
      brief: { kind: "argument" },
      modelFlag: "--model",
    });
    expect(back.overrides.claude).toBeUndefined();
  });

  it("tells Automatic from By hand when comparing a brief", () => {
    const automatic = updateAgent(DEFAULT_AGENT_SETTINGS, "freebuff", {
      brief: AUTO_BRIEF,
    });
    expect(automatic.overrides.freebuff?.brief).toEqual({
      kind: "manual",
      auto: true,
    });
    const byHand = updateAgent(automatic, "freebuff", { brief: MANUAL_BRIEF });
    expect(byHand.overrides.freebuff).toBeUndefined();
  });

  it("saves By hand for pi and drops the override at its default", () => {
    const byHand = updateAgent(DEFAULT_AGENT_SETTINGS, "pi", {
      brief: MANUAL_BRIEF,
    });
    expect(byHand.overrides.pi?.brief).toEqual({ kind: "manual" });
    const back = updateAgent(byHand, "pi", { brief: { kind: "argument" } });
    expect(back.overrides.pi).toBeUndefined();
  });

  it("keeps MANUAL_BRIEF for custom agents from an old browser", () => {
    const settings = normalizeAgentSettings({
      custom: [
        {
          id: "custom-ab12",
          label: "Old",
          command: "old",
          brief: { kind: "manual" },
        },
      ],
    });
    expect(settings.custom[0].brief).toEqual({ kind: "manual" });
  });

  it("round-trips unknown saved values by dropping malformed entries", () => {
    const settings = normalizeAgentSettings({
      overrides: {
        claude: { label: "  My Claude  ", command: "claude --x" },
        bogus: { label: "Nope" },
      },
      custom: [
        { id: "custom-ab12", label: "Mine", command: "mine", enabled: false },
        { id: "custom-ab12", label: "Dupe", command: "mine2" },
        { id: "bad id", label: "Bad", command: "bad" },
      ],
      order: ["custom-ab12", "claude", "claude", "unknown"],
    });
    const profiles = resolveAgentProfiles({
      ...settings,
      builtins: hostBuiltins,
    });
    expect(profiles[0].id).toBe("custom-ab12");
    expect(profiles.find((p) => p.id === "claude")?.label).toBe("My Claude");
    expect(settings.custom).toHaveLength(1);
    expect(settings.order).toEqual(["custom-ab12", "claude"]);
    expect(enabledAgentProfiles(settings).map((p) => p.id)).not.toContain(
      "custom-ab12",
    );
  });

  it("caps custom agents at 32 and labels at 40 chars", () => {
    const many = Array.from({ length: 40 }, (_, i) => ({
      id: `custom-${String(i).padStart(4, "0")}`,
      label: "L",
      command: "c",
    }));
    const settings = normalizeAgentSettings({ custom: many });
    expect(settings.custom).toHaveLength(32);
    expect(canAddCustomAgent(settings)).toBe(false);
    const long = normalizeAgentSettings({
      custom: [{ id: "custom-zzzz", label: "x".repeat(41), command: "c" }],
    });
    expect(long.custom).toHaveLength(0);
  });

  it("resets a built-in override when edited back to the default", () => {
    const changed = updateAgent(DEFAULT_AGENT_SETTINGS, "claude", {
      label: "Renamed",
    });
    expect(changed.overrides.claude?.label).toBe("Renamed");
    const reset = updateAgent(changed, "claude", { label: "Claude" });
    expect(reset.overrides.claude).toBeUndefined();
  });
});

describe("Freebuff", () => {
  const settings = {
    ...DEFAULT_AGENT_SETTINGS,
    builtins: hostBuiltins.map((b) =>
      b.id === "freebuff"
        ? { ...b, command: "freebuff-auth run auto", elsewhere: "freebuff" }
        : b,
    ),
  };
  const freebuff = (from = settings) =>
    resolveAgentProfiles(from as typeof EMPTY_SETTINGS).find(
      (a) => a.id === "freebuff",
    )!;

  it("uses the host's command here and plain freebuff elsewhere", () => {
    expect(commandForWorkspace(freebuff(), "local")).toBe(
      "freebuff-auth run auto",
    );
    expect(commandForWorkspace(freebuff(), "ssh:box")).toBe("freebuff");
  });

  it("keeps a command the person set, also plain freebuff", () => {
    const own = updateAgent(settings as typeof EMPTY_SETTINGS, "freebuff", {
      command: "freebuff",
    });
    expect(own.overrides.freebuff?.command).toBe("freebuff");
    const agent = resolveAgentProfiles(own).find((a) => a.id === "freebuff")!;
    expect(commandForWorkspace(agent, "local")).toBe("freebuff");
    expect(commandForWorkspace(agent, "ssh:box")).toBe("freebuff");
  });

  it("is recognised by its id and its command, not by one workspace", () => {
    const [claude] = resolveAgentProfiles(DEFAULT_AGENT_SETTINGS);
    expect(startsFreebuff(claude)).toBe(false);
    const mixed = { ...claude, workspaceCommands: { "ssh:box": "freebuff" } };
    expect(startsFreebuff(mixed)).toBe(false);
    expect(startsFreebuff({ ...claude, command: "freebuff" })).toBe(true);
    expect(startsFreebuff({ ...freebuff(), command: "my-wrapper" })).toBe(true);
  });

  it("is recognised behind other commands, like on the host", () => {
    for (const command of [
      "freebuff",
      "freebuff-auth run auto",
      "env A=1 /opt/FreeBuff-Auth run auto",
      "npx --package=@me/freebuff-switch x",
      "npx freebuff@latest",
      "sh -c 'freebuff'",
    ])
      expect(namesFreebuff(command), command).toBe(true);
    for (const command of ["aider --model x", "npx some-agent", ""])
      expect(namesFreebuff(command), command).toBe(false);
  });
});
