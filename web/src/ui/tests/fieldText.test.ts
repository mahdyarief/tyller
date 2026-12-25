import { globSync, readFileSync } from "node:fs";
import ts from "typescript";
import { expect, it } from "vitest";
import { classTexts, constantsOf } from "./classTexts";

/** What a file may still do: `file`, the finding, and why. */
const EXCEPTIONS: [file: string, wrong: string, reason: string][] = [
  ["web/PairingScreen.tsx", "text-base", "the code is read digit by digit"],
];

const FIELD =
  /^(input|textarea|Input|Textarea|CommandInput|InlineRename|Select|PreferenceSelect|PreferenceInput)$/;

/** A text size above 12 px, also behind a variant such as `pointer-coarse:`. */
const large = (word: string) => {
  const size =
    /(?:^|:)text-(?:(sm|base|lg|\d?xl)|\[([\d.]+)(px|rem)\])!?$/.exec(word);
  if (!size) return false;
  return !!size[1] || Number(size[2]) * (size[3] === "rem" ? 16 : 1) > 12;
};

function problems(file: string, source: string) {
  const root = ts.createSourceFile(
    file,
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  );
  const constants = constantsOf(root);
  const found: { file: string; line: number; wrong: string }[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tag = node.tagName.getText();
      const line = root.getLineAndCharacterOfPosition(node.getStart()).line + 1;
      if (tag === "select") found.push({ file, line, wrong: "<select>" });
      if (FIELD.test(tag))
        for (const item of node.attributes.properties)
          if (
            ts.isJsxAttribute(item) &&
            /^(class|itemClass)$/.test(item.name.getText()) &&
            item.initializer
          )
            for (const word of classTexts(item.initializer, constants)
              .join(" ")
              .split(/\s+/)
              .filter(large))
              found.push({ file, line, wrong: word });
    }
    ts.forEachChild(node, visit);
  };
  visit(root);
  return found;
}

/** The rules of a stylesheet that make a field 16 px for a coarse pointer. */
const coarseFields = (css: string) =>
  css
    .split(/@media[^{]*pointer:\s*coarse[^{]*\{/)
    .slice(1)
    .flatMap((part) => part.split(/\n\}/)[0].match(/[^{}]+\{[^{}]*\}/g) ?? [])
    .filter(
      (rule) =>
        /(input|textarea|select)\b[^{]*\{/.test(rule) &&
        /font-size:\s*(16px|1rem)/.test(rule),
    );

it("finds a native select and large text in a field", () => {
  const wrong = (jsx: string) => problems("x.tsx", jsx).map((p) => p.wrong);
  expect(wrong("<select />")).toEqual(["<select>"]);
  expect(wrong('<Input class="h-7 text-sm" />')).toEqual(["text-sm"]);
  expect(
    wrong('const A = "pointer-coarse:text-base"; <input class={cn(A)} />'),
  ).toEqual(["pointer-coarse:text-base"]);
  expect(wrong('<textarea class="text-[12.5px]" />')).toEqual([
    "text-[12.5px]",
  ]);
  expect(wrong('<Input class="text-xs text-right text-[11px]" />')).toEqual([]);
  expect(wrong('<h2 class="text-base" />')).toEqual([]);
  expect(
    coarseFields(
      "@media (pointer: coarse) {\n  .a input {\n    font-size: 16px;\n  }\n}\n",
    ),
  ).toHaveLength(1);
});

it("uses the shared dropdown and keeps field text at 12 px", () => {
  const read = (pattern: string) =>
    globSync(pattern)
      .map((file) => file.replaceAll("\\", "/"))
      .filter((file) => !file.includes("/tests/"))
      .map((file) => [
        file.replace("web/src/", ""),
        readFileSync(file, "utf8"),
      ]);
  const found = read("web/src/**/*.tsx").flatMap(([file, source]) =>
    problems(file, source),
  );
  const allows = (
    [file, wrong]: (typeof EXCEPTIONS)[number],
    item: (typeof found)[number],
  ) => item.file === file && item.wrong === wrong;
  expect(
    found
      .filter((item) => !EXCEPTIONS.some((e) => allows(e, item)))
      .map((item) => `${item.file}:${item.line} ${item.wrong}`),
  ).toEqual([]);
  // An exception nobody needs any more has to go.
  expect(
    EXCEPTIONS.filter((e) => !found.some((item) => allows(e, item))),
  ).toEqual([]);
  expect(
    read("web/src/**/*.css").flatMap(([file, css]) =>
      coarseFields(css).map((rule) => `${file} ${rule.trim()}`),
    ),
  ).toEqual([]);
});
