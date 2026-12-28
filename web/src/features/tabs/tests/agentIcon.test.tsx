import { normalizeAgentSettings } from "@/features/agents/lib/profiles";
import { AgentMark } from "@/features/header/AgentMark";
import { SidebarRail } from "@/features/sidebar/SidebarRail";
import {
  BotIcon,
  ClaudeIcon,
  CodeIcon,
  CommandIcon,
  ComputerTerminal02Icon,
} from "@hugeicons/core-free-icons";
import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, expect, it } from "vitest";
import { AgentGlyph } from "../TabPresentation";

afterEach(cleanup);
const shape = (root: Element | null) =>
  [...(root?.querySelectorAll("path") ?? [])].map((p) => p.getAttribute("d"));
const drawn = (icon: typeof BotIcon) => icon.map(([, path]) => path.d);
const robot = drawn(BotIcon);

it("draws OpenClaude, CommandCode and Kilo Code the same everywhere", () => {
  for (const [agent, icon] of [
    ["openclaude", ClaudeIcon],
    ["commandcode", CommandIcon],
    ["kilo", CodeIcon],
  ] as const) {
    const ui = render(() => (
      <>
        <AgentGlyph agent={agent} size={14} />
        <AgentMark agent={agent} size={14} />
      </>
    ));
    const marks = [...ui.container.querySelectorAll("svg")];
    expect(marks.map(shape)).toEqual([drawn(icon), drawn(icon)]);
    cleanup();
  }
});

it("shows an agent without its own logo as a robot everywhere", () => {
  // A choice saved before the robot, as settings read it back.
  const [saved] = normalizeAgentSettings({
    custom: [
      {
        id: "custom-0123456789abcdef",
        label: "Mine",
        command: "mine",
        icon: "agent",
      },
    ],
  }).custom;
  expect(saved?.icon).toBe("agent");
  const ui = render(() => (
    <>
      <i data-testid="choice">
        <AgentGlyph agent={saved!.icon} size={14} />
      </i>
      <i data-testid="notice">
        <AgentMark agent="mine" size={14} />
      </i>
      <SidebarRail agentsEnabled view="agents" onSelect={() => {}} />
    </>
  ));
  for (const place of [
    ui.getByTestId("choice"),
    ui.getByTestId("notice"),
  ])
    expect(shape(place)).toEqual(robot);
  expect(shape(ui.getByRole("button", { name: "Terminals" }))).toEqual(drawn(ComputerTerminal02Icon));
});
