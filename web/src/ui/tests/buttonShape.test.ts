import { globSync, readFileSync } from "node:fs";
import ts from "typescript";
import { expect, it } from "vitest";
import { classTexts, constantsOf } from "./classTexts";

/**
 * Elements a person presses that may be rounder than rounded-md or taller than
 * 28 px with a mouse: `file`, a part of its classes, and why.
 */
const EXCEPTIONS: [file: string, classes: string, reason: string][] = [
  ["features/orchestration/coordinator-chat/JumpToLatest.tsx", "rounded-full bg-card", "floating jump to latest circle"],
  [
    "features/settings/ThemesSection.tsx",
    "gap-3 rounded-lg p-2.5",
    "theme card with a picture",
  ],
  ["features/sidebar/SidebarRail.tsx", "h-10 shrink-0", "sidebar rail"],
  ["features/sidebar/SidebarRail.tsx", "size-10 shrink-0", "sidebar rail"],
  [
    "features/source-control/ChangedFiles.tsx",
    "h-[30px]",
    "list row that holds buttons",
  ],
  [
    "features/header/BellCard.tsx",
    "gap-2.5 rounded-md px-2 py-2",
    "list row with two lines",
  ],
  [
    "features/header/WorkRow.tsx",
    "gap-2.5 rounded-md px-2 py-2",
    "list row with two lines",
  ],
  [
    "features/settings/mcp/McpManager.tsx",
    "gap-0.5 px-3 py-2 text-left",
    "list row with two lines",
  ],
  ["ui/option-list.tsx", "min-h-9", "answer to a question, may wrap"],
  ["ui/toggle.tsx", "h-8 min-w-8", "unused lg size; using it fails here"],
  ["web/terminal/TypingBar.tsx", "h-9", "terminal keys for a finger"],
];

const PRESSED =
  /^(button|tab|option|menuitem|menuitemradio|menuitemcheckbox|radio|treeitem)$/;
const LINE: Record<string, number> = { xs: 16, sm: 20, base: 24, lg: 28 };

/** The size in px of `h-8`, `p-2.5` or `h-[30px]`; other units count as 0. */
const px = (value: string) =>
  value.startsWith("[")
    ? Number(/^\[([\d.]+)px\]$/.exec(value)?.[1] ?? 0)
    : Number(value) * 4 || 0;

function problem(classes: string): string | undefined {
  // Words with a variant (`hover:`, `pointer-coarse:`) are not the resting shape.
  const words = classes.split(/\s+/).map((word) => word.replace(/!$/, ""));
  const round = words.find(
    (word) =>
      /^rounded-(\w+-)?(lg|xl|[2-4]xl|full)$/.test(word) ||
      px(/^rounded-(\[.+)/.exec(word)?.[1] ?? "") > 5,
  );
  if (round) return round;
  const tall = words.find(
    (word) => px(/^(?:min-)?(?:h|size)-(.+)/.exec(word)?.[1] ?? "") > 28,
  );
  if (tall) return tall;
  if (words.some((word) => /^(h|size)-/.test(word))) return;
  const text =
    words
      .map((word) => LINE[/^text-(\w+)$/.exec(word)?.[1] ?? ""] ?? 0)
      .find(Boolean) ?? 16;
  const padding = words.find(
    (word) => text + 2 * px(/^py?-(.+)/.exec(word)?.[1] ?? "") > 28,
  );
  return padding && `${padding} around ${text} px of text`;
}

function pressables(file: string, source: string) {
  const root = ts.createSourceFile(
    file,
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  );
  const constants = constantsOf(root);
  const found: { line: number; classes: string }[] = [];
  const add = (node: ts.Node, value: ts.Node) =>
    found.push({
      line: root.getLineAndCharacterOfPosition(node.getStart()).line + 1,
      classes: classTexts(value, constants).join(" "),
    });
  const visit = (node: ts.Node) => {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const attributes = new Map<string, ts.Node>();
      for (const item of node.attributes.properties)
        if (ts.isJsxAttribute(item) && item.initializer)
          attributes.set(item.name.getText(), item.initializer);
      const tag = node.tagName.getText();
      const role = attributes.get("role")?.getText().slice(1, -1) ?? "";
      const classes = attributes.get("class");
      if (
        classes &&
        (/^(button|a|Button|MenuItem|Toggle)$/.test(tag) || PRESSED.test(role))
      )
        add(node, classes);
      const size = attributes.get("size")?.getText() ?? "";
      if (/^(Button|Toggle)$/.test(tag) && /"(icon-)?lg"/.test(size))
        found.push({ line: 0, classes: "h-8" });
    }
    if (
      (ts.isJsxAttribute(node) || ts.isPropertyAssignment(node)) &&
      node.name.getText() === "itemClass" &&
      node.initializer
    )
      add(node, node.initializer);
    ts.forEachChild(node, visit);
  };
  visit(root);
  return found;
}

const shapes = (file: string, source: string) =>
  pressables(file, source).flatMap(({ line, classes }) => {
    const wrong = problem(classes);
    return wrong ? [{ file, line, classes, wrong }] : [];
  });

it("finds a round or tall button, also behind a constant or a row's class", () => {
  const wrong = (jsx: string) => shapes("x.tsx", jsx).map((item) => item.wrong);
  expect(wrong('<button class="rounded-full h-6" />')).toEqual([
    "rounded-full",
  ]);
  expect(
    wrong('const A = "rounded-xl"; <button class={cn(A, "h-7")} />'),
  ).toEqual(["rounded-xl"]);
  expect(wrong('<div role="tab" class="h-[30px]" />')).toEqual(["h-[30px]"]);
  expect(wrong('<button class="px-3 py-2 text-sm" />')).toEqual([
    "py-2 around 20 px of text",
  ]);
  expect(wrong('<Menu itemClass="rounded-lg" />')).toEqual(["rounded-lg"]);
  expect(wrong('<Button size="lg" />')).toEqual(["h-8"]);
  expect(
    wrong('<button class="h-7 rounded-md pointer-coarse:h-9 py-1.5" />'),
  ).toEqual([]);
  expect(wrong('<span class="rounded-full h-10" />')).toEqual([]);
});

it("keeps everything a person presses at rounded-md and 28 px", () => {
  const found = globSync("web/src/**/*.tsx")
    .filter((file) => !file.includes("/tests/"))
    .flatMap((file) =>
      shapes(
        file.replaceAll("\\", "/").replace("web/src/", ""),
        readFileSync(file, "utf8"),
      ),
    );
  const allows = (
    [file, classes]: (typeof EXCEPTIONS)[number],
    item: (typeof found)[number],
  ) =>
    item.file === file && item.classes.replace(/\s+/g, " ").includes(classes);
  expect(
    found
      .filter(
        (item) => !EXCEPTIONS.some((exception) => allows(exception, item)),
      )
      .map((item) => `${item.file}:${item.line} ${item.wrong}`),
  ).toEqual([]);
  // An exception nobody needs any more has to go.
  expect(
    EXCEPTIONS.filter(
      (exception) => !found.some((item) => allows(exception, item)),
    ),
  ).toEqual([]);
});
