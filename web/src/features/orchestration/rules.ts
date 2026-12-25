import { commands, type WorkspaceEnv } from "@/core/commands";
import {
  commands as editor,
  type EditorFileVersion,
} from "@/core/editorBindings";

/** The folder of a Space, as the editor reaches it. */
export type RulesPlace = {
  root: string | null;
  env: WorkspaceEnv;
  /** False on a device that may only read files. */
  canWrite: boolean;
  /** Why the files cannot be reached now. */
  blocked?: string;
};

export type RulesFound =
  | { kind: "open"; path: string; notice?: string }
  | { kind: "create"; claude: boolean }
  | { kind: "share"; content: string; version: EditorFileVersion }
  /** CLAUDE.md is there, but may not be moved. */
  | { kind: "claudeOnly"; reason: string };

export const AGENTS = "AGENTS.md";
export const CLAUDE = "CLAUDE.md";
export const IMPORT_LINE = "@AGENTS.md\n";
export const CLAUDE_NOTICE = "Claude reads CLAUDE.md here, not this file";
export const RULES_TEMPLATE = `# Rules

- Run the tests before you say that a task is done.

## For the coordinator

- Give each worker one small task and check its result.
`;
const WHY_NOT = "It may exist by now, or this folder cannot be written.";
const HEADING = "## For the coordinator";

export function rulesBlocked(place: RulesPlace): string | undefined {
  return place.root ? place.blocked : "This Space has no folder";
}

const trimmed = (root: string) => root.replace(/[\\/]+$/, "");
export const rulesPath = (place: RulesPlace, name: string) =>
  `${trimmed(place.root ?? "")}/${name}`;

// shortcut: an import inside a code block also counts; parse Markdown if someone hits that.
export const importsAgents = (text: string) =>
  /(^|\s)@(\.\/)?AGENTS\.md(?![\w/-]|\.\w)/m.test(text);

/** Puts text right under the coordinator heading, which is added if missing. */
export function withCoordinatorRules(content: string, text: string): string {
  const eol = content.includes("\r\n") ? "\r\n" : "\n";
  const lines = text.trim().split(/\r?\n/).join(eol);
  // Whole lines only, so a short text inside another word is not lost.
  if (`${eol}${content}${eol}`.includes(eol + lines + eol)) return content;
  const heading = /^## For the coordinator[ \t]*$/m.exec(
    content.replaceAll("\r", " "),
  );
  if (!heading) {
    const before = content.trimEnd();
    return `${before}${before ? eol + eol : ""}${HEADING}${eol}${eol}${lines}${eol}`;
  }
  const end = heading.index + HEADING.length;
  const rest = content.slice(end).replace(/^[ \t]*(\r?\n)*/, "");
  return `${content.slice(0, end)}${eol}${eol}${lines}${eol}${rest ? eol + rest : ""}`;
}

async function kinds(place: RulesPlace) {
  // A listing also shows a link whose target is gone; a stat does not.
  const entries = await commands
    .fsReadDir(place.root ?? "", true, false, place.env)
    .catch(() => {
      throw new Error("Tyller cannot read the folder of this Space.");
    });
  const kind = (name: string) => entries.find((e) => e.name === name)?.kind;
  return { agents: kind(AGENTS), claude: kind(CLAUDE) };
}

/** The real path of a file, refused when a link leads out of the folder. */
async function inside(place: RulesPlace, name: string): Promise<string> {
  const [root, path] = await Promise.all([
    commands.fsCanonicalize(place.root ?? "", place.env, null),
    commands.fsCanonicalize(rulesPath(place, name), place.env, null),
  ]);
  if (!path.startsWith(`${trimmed(root)}/`))
    throw new Error(`${name} is a link to a file outside this folder.`);
  return path;
}

const read = async (place: RulesPlace, name: string) => {
  const { file, version } = await editor.fsReadEditorFile(
    rulesPath(place, name),
    place.env,
    false,
  );
  return file.kind === "text" && version
    ? { content: file.content, version }
    : undefined;
};

/** Whether Claude would miss AGENTS.md, because its own file hides it. */
async function claudeMisses(
  place: RulesPlace,
  found: Awaited<ReturnType<typeof kinds>>,
) {
  if (!found.claude) return false;
  try {
    const [agents, claude] = await Promise.all([
      inside(place, AGENTS),
      inside(place, CLAUDE),
    ]);
    if (agents === claude) return false;
    return !importsAgents((await read(place, CLAUDE))?.content ?? "");
  } catch {
    return true;
  }
}

export async function findRules(place: RulesPlace): Promise<RulesFound> {
  const found = await kinds(place);
  if (found.agents === "dir") throw new Error(`${AGENTS} is a folder.`);
  if (found.agents) {
    if (found.agents === "symlink") await inside(place, AGENTS);
    return {
      kind: "open",
      path: rulesPath(place, AGENTS),
      notice: (await claudeMisses(place, found)) ? CLAUDE_NOTICE : undefined,
    };
  }
  if (!found.claude) return { kind: "create", claude: true };
  if (found.claude === "dir") throw new Error(`${CLAUDE} is a folder.`);
  if (found.claude === "symlink")
    return {
      kind: "claudeOnly",
      reason: "CLAUDE.md is a link, so Tyller does not change it.",
    };
  const claude = await read(place, CLAUDE);
  if (!claude)
    return {
      kind: "claudeOnly",
      reason: "CLAUDE.md is too large or not plain text.",
    };
  if (importsAgents(claude.content)) return { kind: "create", claude: false };
  return { kind: "share", ...claude };
}

/** Opens CLAUDE.md only when it stays in the folder. */
export async function claudePath(place: RulesPlace): Promise<string> {
  await inside(place, CLAUDE);
  return rulesPath(place, CLAUDE);
}

/** Fails when the file appeared meanwhile; it never overwrites. */
async function createFile(place: RulesPlace, name: string, content: string) {
  const root = place.root ?? "";
  await editor.fsSaveFileAs(rulesPath(place, name), root, content, place.env);
}

export async function createRules(place: RulesPlace, claude: boolean) {
  try {
    await createFile(place, AGENTS, RULES_TEMPLATE);
  } catch {
    throw new Error(`AGENTS.md was not created. ${WHY_NOT}`);
  }
  if (!claude) return;
  try {
    await createFile(place, CLAUDE, IMPORT_LINE);
  } catch {
    throw new Error(`AGENTS.md is created, but CLAUDE.md is not. ${WHY_NOT}`);
  }
}

/** Moves CLAUDE.md to AGENTS.md. CLAUDE.md changes last, and only if it is still the file that was shown. */
export async function shareRules(
  place: RulesPlace,
  seen: { content: string; version: EditorFileVersion },
) {
  const changed = "CLAUDE.md changed meanwhile, so it stays as it is.";
  const found = await kinds(place);
  const now = found.claude === "file" ? await read(place, CLAUDE) : undefined;
  if (now?.content !== seen.content) throw new Error(changed);
  try {
    await createFile(place, AGENTS, seen.content);
  } catch {
    throw new Error(
      `CLAUDE.md stays as it is, because AGENTS.md was not created. ${WHY_NOT}`,
    );
  }
  let saved = false;
  try {
    // The listing again: a save would replace a link that appeared meanwhile.
    if (
      (await read(place, AGENTS))?.content === seen.content &&
      (await kinds(place)).claude === "file"
    )
      saved =
        (
          await editor.fsSaveEditorFile(
            rulesPath(place, CLAUDE),
            IMPORT_LINE,
            seen.version,
            place.env,
          )
        ).kind === "saved";
  } catch {}
  if (!saved)
    throw new Error(
      "CLAUDE.md stays as it is: it changed meanwhile or could not be written. AGENTS.md is new; check its text.",
    );
}

/** Adds the old start text to AGENTS.md; returns the line to show, if any. */
export async function moveToRules(place: RulesPlace, text: string) {
  const found = await kinds(place);
  if (!found.agents)
    throw new Error("There is no AGENTS.md yet. Press Rules to make it first.");
  if (found.agents !== "file")
    throw new Error("AGENTS.md is not a plain file here. Add the text there yourself.");
  const file = await read(place, AGENTS);
  if (!file) throw new Error("AGENTS.md is too large or not plain text.");
  const next = withCoordinatorRules(file.content, text);
  if (next !== file.content) {
    const saved = await editor
      .fsSaveEditorFile(
        rulesPath(place, AGENTS),
        next,
        file.version,
        place.env,
      )
      .catch(() => undefined);
    if (saved?.kind !== "saved")
      throw new Error(
        "The start text stays here: AGENTS.md changed meanwhile or could not be written.",
      );
  }
  return (await claudeMisses(place, found)) ? CLAUDE_NOTICE : undefined;
}
