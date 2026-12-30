import type {
  Tab_Serialize,
  TabGroup_Serialize as TabGroup,
  WorkspaceEnv,
} from "@/core/commands";
import { parentDir } from "@/core/pathParent";
import { IS_WINDOWS } from "@/core/platform";
import { agentSettings } from "@/features/agents/lib/agentStore";
import { displayAgent } from "@/features/agents/lib/format";
import { activeTerminalCwd } from "@/features/input-bar";
import { createEffect, createMemo } from "solid-js";
import { findPlaces, placeOf, tidy } from "./places";
import { tabLabel } from "./TabPresentation";

/** The main tabs of a Space in the order of its strip. */
export function groupStrip(
  view:
    | { tabs: readonly Tab_Serialize[]; tabGroups?: readonly TabGroup[] }
    | undefined,
): TabGroup[] {
  const groups = new Map(
    (view?.tabGroups ?? []).flatMap((group) =>
      group.tabs.map((id) => [id, group] as const),
    ),
  );
  return [
    ...new Set(
      (view?.tabs ?? []).map(
        ({ id }) => groups.get(id) ?? { tabs: [id], activeTabId: id },
      ),
    ),
  ];
}

/** A main tab with its tabs at hand. Its first tab stands for it, as in the state. */
export type MainTab = {
  id: number;
  tabs: readonly Tab_Serialize[];
  activeTabId: number;
  agent?: string;
};

export function mainTabs(
  groups: readonly TabGroup[],
  tabs: readonly Tab_Serialize[],
): MainTab[] {
  const byId = new Map(tabs.map((tab) => [tab.id, tab]));
  return groups.flatMap((group) => {
    const members = group.tabs.flatMap((id) => byId.get(id) ?? []);
    return members.length
      ? [
          {
            id: members[0].id,
            tabs: members,
            activeTabId: group.activeTabId,
            agent: group.agent,
          },
        ]
      : [];
  });
}

/** The agent a main tab is named after; none once its own entry is deleted. */
export const mainTabAgent = ({ agent }: MainTab) =>
  agent?.startsWith("custom-") &&
  !agentSettings().custom.some(({ id }) => id === agent)
    ? undefined
    : agent;

/** Private terminals keep their own icon and tell nobody their folder. */
export const isPrivate = (tab: Tab_Serialize) =>
  tab.kind === "terminal" && tab.private;

function folderOf(tab: Tab_Serialize) {
  if (isPrivate(tab)) return;
  const dir =
    tab.kind === "terminal"
      ? activeTerminalCwd(tab)
      : (tab.repoRoot ?? (tab.path && parentDir(tab.path, IS_WINDOWS, "")));
  return dir ? tidy(dir) : undefined;
}

const last = (path: string) => path.split("/").filter(Boolean).at(-1) ?? "/";

type Draft = {
  id: number;
  name: string;
  folder: string;
  given: boolean;
  shell?: string;
};

// Only the executable in an explicit shell path, never a command line.
function shellName(tab: Tab_Serialize) {
  if (tab.kind !== "terminal" || tab.private || !tab.shell) return;
  return /^(?:[a-z]:)?(?:[\w.+-]*[\\/])*([\w.+-]{1,20})$/i.exec(tab.shell)?.[1];
}

function shared(drafts: readonly Draft[]) {
  const same = new Map<string, Draft[]>();
  for (const draft of drafts) {
    const group = same.get(draft.name);
    if (group) group.push(draft);
    else same.set(draft.name, [draft]);
  }
  return [...same.values()].filter((group) => group.length > 1);
}

function folderLabel({ folder, name, given }: Draft) {
  if (given || !folder) return name;
  const parts = folder.split("/").filter(Boolean);
  const parent = parts.at(-2);
  const leaf = parts.at(-1);
  const detail = leaf === name ? parent : leaf;
  if (!detail || !/^[\p{L}\p{N}._-]{1,20}$/u.test(detail)) return name;
  return leaf === name ? `${detail}/${name}` : `${name} · ${detail}`;
}

function qualify(drafts: Draft[]) {
  for (const group of shared(drafts)) {
    const labels = group.map(folderLabel);
    if (new Set(labels).size < 2) continue;
    group.forEach((draft, i) => {
      draft.name = labels[i];
    });
  }
  for (const group of shared(drafts)) {
    for (const draft of group) {
      if (!draft.given && draft.shell && draft.shell !== draft.name)
        draft.name += ` · ${draft.shell}`;
    }
  }
}

/** All cards of one main tab share names, even when one is maximized. */
export function cardTabNames(tabs: readonly Tab_Serialize[]) {
  const drafts = tabs.map((tab) => ({
    id: tab.id,
    name: tabLabel(tab),
    given: tab.kind !== "terminal" || !!tab.customTitle,
    folder: tab.kind === "terminal" ? (folderOf(tab) ?? "") : "",
    shell: shellName(tab),
  }));
  qualify(drafts);
  const taken = new Set(drafts.map(({ name }) => name));
  for (const group of shared(drafts)) {
    for (const draft of group) {
      if (draft.given) continue;
      const base = `${draft.name} #${draft.id}`;
      draft.name = base;
      let n = 2;
      while (taken.has(draft.name)) draft.name = `${base}.${n++}`;
      taken.add(draft.name);
    }
  }
  return new Map(drafts.map(({ id, name }) => [id, name]));
}

// A main tab keeps its number while its name is shared, whatever its neighbours do.
const numbers = new Map<number, { name: string; number: number }>();

/** Names as upstream's `tabNames.ts` gives them to its top strip. */
export function mainTabNames(
  strip: readonly MainTab[],
): ReadonlyMap<number, string> {
  const names = new Map<number, string>();
  const drafts: Draft[] = [];
  for (const main of strip) {
    const agent = mainTabAgent(main);
    if (agent) {
      drafts.push({
        id: main.id,
        name: displayAgent(agent),
        folder: "",
        given: true,
      });
      continue;
    }
    const [tab] = main.tabs;
    const cwd = folderOf(tab);
    // The project the folder belongs to, so that `cd src` renames nothing.
    const folder = cwd && (placeOf(cwd)?.root ?? cwd);
    const title = tab.kind === "terminal" ? tab.customTitle : null;
    drafts.push({
      id: main.id,
      name: title || (folder ? last(folder) : tabLabel(tab)),
      folder: folder ?? "",
      given: !!title,
      shell: shellName(tab),
    });
  }
  for (const group of shared(drafts))
    for (const draft of group) {
      const main = strip.find(({ id }) => id === draft.id);
      if (
        !draft.given &&
        main?.tabs.length === 1 &&
        main.tabs[0].kind === "editor"
      )
        draft.name += ` · ${main.tabs[0].title}`;
    }
  qualify(drafts);
  const reserved = new Set(drafts.map(({ name }) => name));
  const numbered = new Set<number>();
  for (const group of shared(drafts)) {
    const taken = new Set<number>();
    if (group.some((draft) => draft.given)) taken.add(1);
    const automatic = group.filter((draft) => !draft.given);
    const available = (n: number) =>
      !taken.has(n) && (n === 1 || !reserved.has(`${group[0].name} ${n}`));
    for (const { id, name } of automatic) {
      numbered.add(id);
      const old = numbers.get(id);
      if (old?.name === name && available(old.number)) taken.add(old.number);
      else numbers.delete(id);
    }
    for (const draft of automatic) {
      let number = numbers.get(draft.id)?.number;
      if (!number) {
        number = 1;
        while (!available(number)) number++;
        taken.add(number);
        numbers.set(draft.id, { name: draft.name, number });
      }
      if (number > 1) draft.name += ` ${number}`;
    }
  }
  for (const { id, name } of drafts) {
    if (!numbered.has(id)) numbers.delete(id);
    names.set(id, name);
  }
  return names;
}

/** The names, with the project of each folder looked up as it appears. */
export function createMainTabNames(
  strip: () => readonly MainTab[] | undefined,
  env: () => WorkspaceEnv | undefined,
) {
  const folders = createMemo(
    () => [
      ...new Set(
        (strip() ?? []).flatMap(({ tabs }) => folderOf(tabs[0]) ?? []),
      ),
    ],
    { equals: (a, b) => a.join("\n") === b.join("\n") },
  );
  createEffect(
    () => [folders(), env()] as const,
    ([paths, where]) => findPlaces(paths, where),
  );
  return createMemo(() => mainTabNames(strip() ?? []));
}
