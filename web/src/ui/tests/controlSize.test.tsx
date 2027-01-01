import { globSync, readFileSync } from "node:fs";
import { buttonVariants } from "@/ui/button";
import { CommandInput, commandItemClass } from "@/ui/command";
import { Input } from "@/ui/input";
import { Select } from "@/ui/select";
import { toggleVariants } from "@/ui/toggle";
import { render } from "@solidjs/web";
import { afterEach, describe, expect, it } from "vitest";

const css = readFileSync("web/src/app/styles/hit-area.css", "utf8");
const words = (value: string) => value.split(/\s+/);

let dispose: (() => void) | undefined;
afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
});

function mount(view: () => unknown) {
  const root = document.createElement("div");
  document.body.append(root);
  dispose = render(view as never, root);
  return root;
}

describe("standard control size", () => {
  it.each([
    ["default", "h-7"],
    ["sm", "h-7"],
    ["xs", "h-6"],
    ["lg", "h-8"],
    ["icon", "size-7"],
    ["icon-sm", "size-7"],
    ["icon-xs", "size-6"],
    ["icon-lg", "size-8"],
  ] as const)("button %s is %s", (size, height) => {
    const classes = words(buttonVariants({ size }));
    expect(classes).toContain(height);
    expect(classes).toContain("text-xs");
    expect(classes).toContain("rounded-md");
    expect(classes).toContain("hit-area");
    expect(classes).not.toContain("text-sm");
  });

  it.each(["default", "sm"] as const)("toggle %s is 28 px high", (size) => {
    const classes = words(toggleVariants({ size }));
    expect(classes).toContain("h-7");
    expect(classes).toContain("text-xs");
    expect(classes).not.toContain("text-sm");
  });

  it("gives fields the height of the buttons beside them", () => {
    const root = mount(() => (
      <>
        <Input />
        <CommandInput />
        <Select
          label="Size"
          value="a"
          options={[{ value: "a", label: "A" }]}
          onChange={() => {}}
        />
      </>
    ));
    const fields = [...root.querySelectorAll("input")];
    const select = root.querySelector("button");
    expect(fields).toHaveLength(2);
    expect(fields[0].classList).toContain("h-7");
    expect(fields[1].parentElement?.classList).toContain("h-7");
    expect(select?.classList).toContain("h-7");
    expect(select?.classList).toContain("text-xs");
    for (const field of fields) expect(field.classList).toContain("text-xs");
    expect(words(commandItemClass)).toContain("text-xs");
  });

  it.each([
    "ui/menu-items.tsx",
    "ui/select-surface.tsx",
    "ui/command.tsx",
    "features/palette/ShellPalette.tsx",
    "features/palette/ResumePalette.tsx",
  ])("rows of %s are 28 px, and 32 px for a finger", (file) => {
    const rows = (
      readFileSync(`web/src/${file}`, "utf8").match(/"[^"\n]*"/g) ?? []
    )
      .map((text) => words(text.slice(1, -1)))
      .filter((row) =>
        row.some((word) => /^pointer-coarse:(h|py)-/.test(word)),
      );
    expect(rows).toHaveLength(1);
    // A line of text-xs is 16 px high.
    const height = (prefix: string) => {
      const sizes = rows[0].flatMap((word) => {
        const [, kind, value] =
          new RegExp(`^${prefix}(h|py)-([\\d.]+)$`).exec(word) ?? [];
        return kind ? [Number(value) * (kind === "h" ? 4 : 8)] : [];
      });
      expect(sizes).toHaveLength(1);
      const fixed = rows[0].some((word) => word.startsWith(`${prefix}h-`));
      return sizes[0] + (fixed ? 0 : 16);
    };
    expect(rows[0]).toContain("text-xs");
    expect(height("")).toBe(28);
    expect(height("pointer-coarse:")).toBe(32);
  });

  it("widens only the touch area, and only for a coarse pointer", () => {
    const area = css.match(/@utility hit-area \{[\s\S]*?\n\}/)?.[0] ?? "";
    expect(area).toContain("@media (pointer: coarse)");
    expect(area).toContain("&::after");
    expect(area).toContain("max(100%, var(--hit-width, 44px))");
    expect(area).toContain("max(100%, var(--hit-height, 44px))");
  });

  it("gives a small icon a 28 px face in a 44 px slot", () => {
    const slot = css.match(/@utility hit-slot \{[\s\S]*?\n\}/)?.[0] ?? "";
    for (const line of [
      "--hit-width: 44px;",
      "--hit-height: 44px;",
      "width: 28px;",
      "height: 28px;",
      "margin: 8px;",
    ])
      expect(slot).toContain(line);
  });

  it("paints no small icon across its touch target", () => {
    const large = globSync("web/src/**/*.tsx")
      .filter((file) => !file.endsWith(".test.tsx"))
      .flatMap((file) =>
      (readFileSync(file, "utf8").match(/["`][^"`\n]*["`]/g) ?? [])
        .filter((text) => /(max-sm|pointer-coarse):size-(9|1\d)\b/.test(text))
        .map((text) => ({ file: file.replace(/.*[\\/]/, ""), text })),
    );
    // Send and Stop reply are the main action of the composer.
    const small = large.filter(({ file }) => file !== "Composer.tsx");
    expect([...new Set(small.map(({ file }) => file))].sort()).toEqual([
      "SpaceList.tsx",
      "SpaceListRows.tsx",
    ]);
    // They change only their color.
    for (const { text } of small) expect(text).not.toMatch(/(^|[\s:])bg-/);
  });

  it("dismisses with a change of color, without a box", () => {
    const classes = buttonVariants({ variant: "plain", size: "icon-sm" });
    expect(words(classes)).toContain("hover:text-foreground");
    expect(classes).not.toMatch(/(hover|aria-expanded):bg-/);
    for (const file of [
      "header/WorkRow",
      "header/BellCard",
      "orchestration/SuggestionList",
      "orchestration/coordinator-chat/attachments/Photo",
    ])
      expect(
        readFileSync(`web/src/features/${file}.tsx`, "utf8"),
      ).toMatch(/variant="plain"[\s\S]{0,60}pointer-coarse:hit-slot/);
  });
});
