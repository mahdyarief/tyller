// @vitest-environment node
import { globSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";

const read = (file: string) => readFileSync(`web/src/${file}`, "utf8");
const tall = /min-h-11|min-h-\[44px\]|(?:^|[\s:])h-11|size-11/;

// Files that hold nothing but a dropdown, its rows or its trigger.
it.each([
  "ui/select.tsx",
  "ui/select-surface.tsx",
  "ui/menu-items.tsx",
  "ui/menu-surface.tsx",
  "ui/command.tsx",
  "features/markdown/OnThisPage.tsx",
  "features/orchestration/AgentSelect.tsx",
  "features/orchestration/MoreMenu.tsx",
  "features/orchestration/RulesRow.tsx",
  "features/orchestration/TaskItemRow.tsx",
  "features/orchestration/TaskStatus.tsx",
  "features/orchestration/board/BoardMenus.tsx",
  "features/orchestration/board/SpaceTiles.tsx",
  "features/orchestration/coordinator-chat/AgentPicker.tsx",
  "features/orchestration/coordinator-chat/ChatSwitcher.tsx",
  "features/orchestration/coordinator-chat/ChoiceList.tsx",
  "features/orchestration/coordinator-chat/CompletionList.tsx",
  "features/settings/PermissionFields.tsx",
  "features/settings/SectionMenu.tsx",
  "features/source-control/BranchPicker.tsx",
  "features/source-control/ChangedFiles.tsx",
  "features/spaces/SpaceList.tsx",
  "features/spaces/SpaceListRows.tsx",
])("%s raises no dropdown row to 44 px", (file) => {
  // A virtual list header is not a row of the menu beside it.
  const source = read(file).replace("h-7 items-center gap-2 px-1 pointer-coarse:h-11", "");
  expect(source).not.toMatch(tall);
});

it("passes no row height to a shared Select or menu", () => {
  for (const file of globSync("web/src/**/*.tsx"))
    for (const [itemClass] of readFileSync(file, "utf8").matchAll(/itemClass="[^"]*"/g))
      expect(itemClass, file).not.toMatch(/(?:^|[\s:"])(?:min-)?h-|size-|py-/);
});

it("gives a list row made of a Button the height of a menu row", () => {
  const css = read("app/styles/mobile.css");
  const row = /\.menu-row\[data-slot="button"\][^{]*[^:]\{([^}]*)\}/.exec(css);
  expect(row?.[1]).toMatch(/height: auto;\s*min-height: 2rem;\s*margin-block: 0;/);
  expect(css).toMatch(/\.menu-row[^{]*::after \{\s*height: 100%;/);
  // Equal specificity: the phone button rule must come first.
  expect(css.indexOf(".menu-row")).toBeGreaterThan(css.lastIndexOf("margin-block: 8px"));
  for (const file of [
    "RulesRow",
    "board/SpaceTiles",
    "coordinator-chat/ChatSwitcher",
    "coordinator-chat/CompletionList",
    "coordinator-chat/RunningWorkers",
  ])
    expect(read(`features/orchestration/${file}.tsx`)).toContain("menu-row");
});
