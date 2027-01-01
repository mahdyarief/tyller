// @vitest-environment node
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (rel: string) =>
  readFileSync(new URL(rel, import.meta.url), "utf8");

const css = read("../panel-controls.css");
const type = read("../card-type.css");
const app = read("../../../app/App.tsx");

describe("Agents panel controls", () => {
  it("is one unlayered stylesheet scoped to .agents-ui", () => {
    expect(css).not.toContain("@layer");
    expect(css).not.toContain("!important");
    expect(css).not.toMatch(
      /(^|\n)\s*(button|select|input|summary|label|article)\s*\{/,
    );
    // Buttons get their size from ui/button.tsx, as everywhere else.
    expect(css).not.toContain('data-slot="button"');
  });

  it("keeps controls 28 px high with panel-sized text on every pointer", () => {
    expect(css).toMatch(/min-height:\s*28px/);
    expect(css).toMatch(/padding:\s*0 10px/);
    expect(css).toMatch(/font-size:\s*12px/);
    expect(css).toMatch(/border-radius:\s*calc\(var\(--radius-md\)/);
  });

  it("expands coarse labels without covering their inputs", () => {
    expect(css).toContain("@media (pointer: coarse)");
    expect(css).toMatch(/min-width:\s*44px/);
    expect(css).toMatch(/min-height:\s*44px/);
    expect(css).toMatch(/height:\s*calc\(100% \+ 16px\)/);
    expect(css).toMatch(
      /label:has\(> \[data-slot="checkbox"\], > \[data-slot="switch"\], > input\[type="radio"\]\)\s*\{\s*min-height: 44px/,
    );
    expect(css).not.toMatch(/label:has\([^)]*\)::after/);
    expect(css).not.toContain("input::after");
  });

  it("draws a 28 px visible field line inside transparent 8 px borders", () => {
    expect(css).toMatch(/height:\s*44px/);
    expect(css).toMatch(/margin-block:\s*-8px/);
    expect(css).toContain("border-width: 8px 1px");
    expect(css).toContain("background-clip: padding-box");
    expect(css).toContain("inset 0 0 0 1px var(--sidebar-border)");
    expect(css).toMatch(/:focus-visible[\s\S]*inset 0 0 0 2px var\(--ring\)/);
  });

  it("keeps task cards equally dense on every pointer and lets labels wrap", () => {
    expect(css).toMatch(/\.agents-task-list \{[^}]*row-gap: 6px/);
    const coarse = css.split("@media (pointer: coarse)").slice(1).map((part) => part.split("\n}\n")[0]).join();
    expect(coarse).not.toMatch(/agents-task-(list|head|lines)/);
    expect(css).toMatch(/article\s*\{[\s\S]*min-height:\s*44px/);
    expect(css).toMatch(/white-space:\s*normal/);
    expect(css).toMatch(/overflow-wrap:\s*anywhere/);
  });

  it("lets tasks, chat cards, questions and suggestions inherit the shell font", () => {
    expect(css).not.toContain("font-family");
    expect(read("../../../app/styles/mobile.css")).not.toContain("font-family");
  });

  it("sets card type on a desktop only and leaves font, zoom and Board alone", () => {
    expect(css).toContain('@import "./card-type.css";');
    // The phone sizes in mobile.css start right below this width.
    expect(type.match(/@media[^{]*/g)).toEqual(["@media (width >= 48rem) and (device-width > 500px) and (device-height > 500px) "]);
    expect(type).not.toMatch(/font-family|zoom:|!important|board/);
    const size = (selector: string) => {
      const rule = type.split("}").find((part) => part.includes(selector));
      return ["font-size", "font-weight"].map(
        (name) => rule?.match(new RegExp(`${name}: ([^;]+)`))?.[1],
      );
    };
    expect(size(".owner-question > strong")).toEqual(["13px", "600"]);
    expect(size("[data-task-title]")).toEqual(["12px", "600"]);
    expect(size("[data-number], [aria-pressed]")).toEqual(["12px", "400"]);
    expect(size("[data-task-meta]")).toEqual(["11px", "400"]);
    expect(size('[data-label="Needs you"]')).toEqual(["11px", "600"]);
  });

  it("keeps the chat task card compact on coarse pointers and phones", () => {
    const mobile = read("../../../app/styles/mobile.css");
    expect(css).toMatch(/\[class~="flex-col"\]:not\(\[data-chat-task-card\]\)/);
    expect(css).toMatch(/\.agents-ui \.agents-task-card \{\s*display: flex;\s*flex-direction: column;\s*row-gap: 0\.25rem;\s*\}/);
    expect(mobile).toMatch(/\.agents-task-card\[data-chat-task-card\] \.agents-task-lines > \[data-step\] \{\s*height: 1\.5rem;\s*min-height: 0;\s*margin-block: -4px;/);
    expect(mobile).toMatch(/@media \(width < 48rem\)[\s\S]*?\.agents-ui \.agents-task-card\[data-chat-task-card\] \{\s*row-gap: 2px;\s*\}/);
  });

  it("opens Done means and events close to their label without shrinking the row", () => {
    const fold = read("../task-fold.css");
    expect(css).toContain('@import "./task-fold.css";');
    expect(css).toMatch(/@media \(pointer: coarse\), \(width < 40rem\) \{\s*\.agents-ui :is\(\.agents-task-card, \.owner-question\) summary \{\s*min-height: 44px/);
    expect(fold.match(/@media[^{]*/g)).toEqual(["@media (pointer: coarse), (width < 40rem) "]);
    expect(fold).toMatch(/:not\(summary\) \{\s*margin-top: -8px;\s*padding-top: 0;/);
    expect(fold).toMatch(/> button:first-child, \[role="alert"\]/);
    expect(fold).not.toMatch(/font|min-height/);
    const detail = read("../TaskDetail.tsx");
    expect(detail.match(/class="task-fold"/g)).toHaveLength(2);
    // Same heights as the label's row in panel-controls.css.
    expect(detail).toContain("flex h-7 items-center max-sm:h-11 pointer-coarse:h-11");
  });

  it("scopes WorkerPanel and ApprovalBar and imports the stylesheet", () => {
    expect(app).toContain(
      'import "@/features/orchestration/panel-controls.css";',
    );
    expect(app).toMatch(
      /<div class="agents-ui contents">\s*<Loading>\s*<ApprovalBar/,
    );
    expect(app).toMatch(
      /<div ref=\{panel\} class="agents-ui contents">\s*<Loading>\s*<WorkerPanel/,
    );
  });
});

it("keeps preview and approval targets in separate rows in the portal", () => {
  expect(css).toMatch(
    /@media \(pointer: coarse\), \(width < 40rem\)\s*\{\s*\.context-review :is\(label, summary, button\)\s*\{\s*min-height: 44px/,
  );
  expect(css).toMatch(
    /\.context-review :is\(summary, button\)::after\s*\{\s*content: none/,
  );
});

it("groups the Space and counts by panel width and contains touch targets", () => {
  // A phone always has two rows, a split beside the panel only without room.
  expect(read("../../../app/styles/mobile.css")).toMatch(
    /@media \(width < 48rem\)[^{]*\{\s*\.chat-actions \{\s*display: contents;\s*\}\s*@container \(width < 30rem\)\s*\{\s*\.chat-title\s*\{[^}]*flex-basis: 100%/,
  );
  expect(css).not.toContain("flex-basis: 100%");
  expect(css).toMatch(/\n\.chat-title \{\s*display: flex;\s*flex: 1 1 auto/);
  expect(css).toMatch(
    /\.chat-header button\s*\{\s*min-width: 44px;\s*\}/,
  );
  // The shared hit area carries the height, so the row stays 28 px.
  expect(css).not.toContain(".chat-header button::after");
});

it("reserves scrollable history and separates the editor from its actions", () => {
  const chat = read("../CoordinatorChat.tsx");
  expect(chat).toContain("space-chat ");
  expect(chat).toContain("composer-actions");
  expect(css).toMatch(/\.space-chat\s*\{\s*container-type: inline-size/);
  expect(css).toMatch(
    /\.space-chat > :has\(> \[role="log"\]\)\s*\{\s*min-height: 8rem/,
  );
  expect(css).toMatch(
    /@container \(width < 20rem\)[\s\S]*?\.coordinator-composer \.message-field\s*\{[^}]*grid-column: 1 \/ -1/,
  );
  expect(css).toMatch(
    /@container \(width < 15rem\)[\s\S]*?\.coordinator-composer\s*\{\s*grid-template-columns: minmax\(0, 1fr\)/,
  );
  expect(css).toMatch(
    /\.chat-decisions\s*\{\s*max-height: max\(44px, 42%\);\s*overflow-y: auto/,
  );
  expect(css).toMatch(/\.composer-actions\s*\{[^}]*flex-wrap: wrap/);
});

it("keeps compact cards and the reserved button space inside phone breakpoints", () => {
  const mobile = read("../../../app/styles/mobile.css");
  expect(app).toContain('import "@/app/styles/mobile.css"');
  expect(mobile).toMatch(/@media \(width < 48rem\)[^{]*\{\s*\.agents-ui \.agents-task-list\s*\{\s*row-gap: 4px/);
  expect(mobile).toMatch(/\.agents-task-card\[data-task-id\]\s*\{\s*padding: 4px 10px;\s*row-gap: 2px/);
  expect(mobile).toMatch(/min-height: 28px;[^}]*margin-block: 8px/);
  expect(mobile).toMatch(/:is\(\.header-tabs, \.card-header\) button::after\s*\{[^}]*width: calc\(100% \+ var\(--hit-room, 0px\)\);\s*height: max\(100%, var\(--hit-height\)\)/);
  expect(mobile).not.toContain("[data-tab-strip] button::after");
  expect(mobile).not.toContain("zoom:");
});
