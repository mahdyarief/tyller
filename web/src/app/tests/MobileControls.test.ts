// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (rel: string) =>
  readFileSync(new URL(rel, import.meta.url), "utf8");

const mobile = read("../styles/mobile.css");
const log = read(
  "../../features/orchestration/coordinator-chat/conversation-log.css",
);
const agentsButton = read("../../features/orchestration/AgentsButton.tsx");
const switcher = read(
  "../../features/orchestration/coordinator-chat/ChatSwitcher.tsx",
);
const page = read("../../features/orchestration/CoordinatorPage.tsx");
const guide = read("../../../../design.md");

describe("compact phone button faces", () => {
  it("covers every panel and shared surface with a 28 px face and 44 px target", () => {
    expect(mobile).toMatch(
      /:is\(\.agents-ui, \[data-slot="popover-content"\], \[data-slot="dialog-content"\], \[data-slot="alert-dialog-content"\], \[data-slot="dropdown-menu-content"\], \[data-slot="context-menu-content"\]\)\s*\[data-slot="button"\]:not\(\[data-number\]\):not\(\[data-board-open\]\):not\(\[data-step\]\)\s*\{\s*min-height: 28px;\s*height: auto;\s*margin-block: 8px;/,
    );
    expect(mobile).toMatch(
      /\[data-slot="button"\]\[class\*="absolute"\][^{]*\{\s*min-height: 28px;\s*height: auto;\s*margin: 0;/,
    );
    expect(mobile).toMatch(
      /:is\(\.agents-ui, \[data-slot="popover-content"\], \[data-slot="dialog-content"\], \[data-slot="alert-dialog-content"\]\)\s*\[data-slot="button"\]\[data-size\^="icon"\]\s*\{\s*width: 28px;\s*height: 28px;\s*min-width: 28px;\s*margin-inline: 8px;/,
    );
    expect(mobile).toMatch(
      /\[data-slot="button"\]:not\(\[data-number\]\):not\(\[data-board-open\]\):not\(\[data-step\]\)::after\s*\{[^}]*width: max\(100%, 44px\);[^}]*height: max\(100%, 44px\)/,
    );
    expect(mobile).toMatch(/\.agents-task-lines > \[data-step\]\s*\{[^}]*min-height: 24px;\s*margin-block: 10px/);
    expect(mobile).toMatch(
      /\.agents-ui \.chat-history > \[role="log"\] > \[data-slot="button"\][^{]*\{\s*margin: -28px 8px 0 auto/,
    );
    expect(mobile).toMatch(
      /\[data-slot="popover-content"\] \[data-ch\] \[data-slot="button"\]\[aria-label="New chat"\]\s*\{\s*margin-inline: 0/,
    );
    expect(mobile).toMatch(
      /\.chat-actions > \[data-slot="button"\]\[data-size\^="icon"\]\[aria-label="Chat settings"\]\s*\{[^}]*margin-left: auto;\s*margin-right: 0/,
    );
    expect(mobile).toMatch(
      /\.coordinator-frame\[data-keyboard\] \.space-chat\s*\{\s*padding-bottom: 4px/,
    );
  });

  it("keeps the app header Coordinator bot on a 28 px face like Search and Board", () => {
    expect(agentsButton).not.toContain("max-sm:h-11");
    expect(agentsButton).not.toContain("max-sm:min-w-7");
    expect(agentsButton).toContain("agents-button");
    expect(mobile).toMatch(
      /\.workspace-header \.agents-button\s*\{\s*min-width: 1\.75rem;\s*gap: 0;\s*padding-inline: 0;/,
    );
  });

  it("puts Chat settings at the right edge below 48 rem", () => {
    expect(mobile).toMatch(
      /\.chat-actions > \[data-slot="button"\]\[data-size\^="icon"\]\[aria-label="Chat settings"\]\s*\{[^}]*margin-left: auto/,
    );
  });
});

describe("phone composer and jump control", () => {
  it("stacks writing above the compact picker and action row with a 4 px gap", () => {
    expect(mobile).toMatch(
      /@media \(width < 40rem\)\s*\{[\s\S]*?\.agents-ui \.coordinator-composer\s*\{[^}]*grid-template-columns: max-content minmax\(0, 1fr\) auto;\s*row-gap: 4px;/,
    );
    expect(mobile).toMatch(
      /@media \(pointer: coarse\)\s*\{\s*\.agents-ui \.coordinator-composer\s*\{\s*row-gap: 4px;\s*\}[\s\S]*?\.coordinator-composer \.message-field\[data-footer\]\s*\{\s*margin-block: 0;/,
    );
    expect(mobile).toMatch(
      /\.agents-ui \.coordinator-composer \.message-field,\s*\.agents-ui \.coordinator-composer \.message-field\[data-footer\]\s*\{[^}]*grid-column: 1 \/ -1;\s*order: -1;\s*margin-block: 0/,
    );
    expect(mobile).toMatch(
      /\.agents-ui \.coordinator-composer \.agent-choice \[data-slot="button"\],\s*\.agents-ui \.coordinator-composer \.composer-actions \[data-slot="button"\]\s*\{\s*margin-block: 0/,
    );
    expect(mobile).toMatch(
      /\.agents-ui \.coordinator-composer \.composer-actions \[data-slot="button"\]::after\s*\{\s*inset: 0 auto auto 50%;\s*transform: translateX\(-50%\)/,
    );
    expect(switcher).toContain("data-ch");
    expect(switcher).toContain("data-cl");
    expect(switcher).toContain("data-cs");
  });

  it("floats the jump control in the log without a slot that moves the layout", () => {
    expect(log).not.toContain("pointer-coarse:size-11");
    expect(log).not.toContain("pointer-coarse:mb-11");
    expect(log).not.toMatch(/\.chat-history:has\(/);
    expect(log).toMatch(/\.cvr\[aria-current="true"\]:has\(> span\)::before\s*\{[^}]*mask: url/);
    expect(log).toMatch(
      /\.chat-history > \[role="log"\] > button\s*\{\s*@apply sticky bottom-2 z-2 -mt-7 mr-2 ml-auto flex;\s*\}/,
    );
    expect(guide).toContain("28 px across");
    expect(guide).toContain("16 px gaps");
    expect(page).toContain('frame.toggleAttribute("data-keyboard", keyboard)');
    expect(page).toContain('frame.removeAttribute("data-keyboard")');
  });

  it("gives the phone status panel 28 px faces with their own 44 px target", () => {
    const rule = (selector: string) => {
      const at = mobile.indexOf(`${selector} {`);
      expect(at).toBeGreaterThan(-1);
      return mobile.slice(at, mobile.indexOf("}", at));
    };
    expect(rule(".phone-status button")).toContain("min-height: 28px;");
    const target = rule(".phone-status button::after");
    expect(target).toContain("width: max(100%, 44px);");
    expect(target).toContain("height: 44px;");
    expect(rule(".phone-status button[data-status-icon]")).toContain(
      "margin-inline: 8px;",
    );
    // 28 px of face and 16 px of room make a row of targets.
    expect(read("../../features/statusbar/PhoneStatus.tsx")).toContain(
      "phone-status absolute inset-x-0 bottom-full flex flex-col gap-4",
    );
    expect(read("../../features/statusbar/StatusBar.tsx")).toContain(
      'props.compact ? "flex-wrap gap-y-4"',
    );
  });
});
