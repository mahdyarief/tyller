import type { BoardSpace, ImportRow, TransferTask } from "./boardRequests";

export const countTasks = (count: number) => (count === 1 ? "1 task" : `${count} tasks`);

/** The version of the file, in every row of a CSV. */
const VERSION = 1;
const COLUMNS = [
  "version",
  "space_id",
  "space_name",
  "task_id",
  "title",
  "note",
  "status",
  "created_at",
  "updated_at",
  "links",
] as const;
export const MAX_FILE_BYTES = 5 * 1024 * 1024;

export type TransferFormat = "csv" | "json";
export type ExportedSpace = {
  space: Pick<BoardSpace, "spaceId" | "name">;
  tasks: readonly TransferTask[];
};

/**
 * A spreadsheet runs a cell that starts like this as a formula. One quote in
 * front stops that; a text that already has quotes there gets one more, so
 * reading takes exactly one away.
 */
const FORMULA = /^'*[=+\-@\t\r\n＝＋－＠]/;
export const escapeCell = (text: string) => (FORMULA.test(text) ? `'${text}` : text);
export const unescapeCell = (text: string) =>
  text.startsWith("'") && FORMULA.test(text) ? text.slice(1) : text;

const iso = (at: number) => new Date(at).toISOString();
const quote = (text: string) =>
  /[",;\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;

export function writeTasks(format: TransferFormat, spaces: readonly ExportedSpace[]) {
  const rows = spaces.flatMap(({ space, tasks }) => tasks.map((task) => ({ space, task })));
  if (format === "json")
    return JSON.stringify(
      {
        version: VERSION,
        tasks: rows.map(({ space, task }) => ({
          spaceId: space.spaceId,
          spaceName: space.name,
          id: task.id,
          title: task.title,
          note: task.note,
          status: task.status,
          createdAt: iso(task.createdAt),
          updatedAt: iso(task.updatedAt),
          links: task.links ?? [],
        })),
      },
      null,
      2,
    );
  const lines = rows.map(({ space, task }) =>
    [
      String(VERSION),
      space.spaceId,
      space.name,
      String(task.id),
      task.title,
      task.note,
      task.status,
      iso(task.createdAt),
      iso(task.updatedAt),
      (task.links ?? []).join(" "),
    ]
      .map((cell) => quote(escapeCell(cell)))
      .join(","),
  );
  // Excel reads the file as UTF-8 only with this mark in front.
  return `\uFEFF${[COLUMNS.join(","), ...lines].join("\r\n")}\r\n`;
}

/** The tasks of one Space in a file. `row` counts as the spreadsheet does. */
export type FileGroup = {
  spaceId: string;
  name: string;
  rows: (ImportRow & { row: number })[];
};
export type TaskFile = { groups: FileGroup[]; broken: number[] };

/** The records of a CSV text, or nothing when a quote is never closed. */
function readCsv(text: string) {
  const head = text.slice(0, text.search(/[\r\n]|$/));
  // Excel writes semicolons where a comma is the decimal sign.
  const separator = head.includes(";") && !head.includes(",") ? ";" : ",";
  const records: string[][] = [];
  let record: string[] = [];
  let cell = "";
  let quoted = false;
  const endCell = () => {
    record.push(cell);
    cell = "";
  };
  const endRecord = () => {
    endCell();
    records.push(record);
    record = [];
  };
  for (let at = 0; at < text.length; at++) {
    const char = text[at];
    if (quoted) {
      if (char !== '"') cell += char;
      else if (text[at + 1] === '"') {
        cell += '"';
        at++;
      } else quoted = false;
    } else if (char === '"' && !cell) quoted = true;
    else if (char === separator) endCell();
    else if (char === "\n" || char === "\r") {
      if (char === "\r" && text[at + 1] === "\n") at++;
      endRecord();
    } else cell += char;
  }
  if (quoted) return;
  if (cell || record.length) endRecord();
  return records;
}

const NEWER = "This file is from a newer version of Tyller. Update Tyller first.";
const NOT_TASKS = "This is not a task file. Choose a CSV or JSON file with a title for every task.";

type Found = { row: number; spaceId: string; name: string; title: string; note: string };

function fromCsv(text: string) {
  const records = readCsv(text);
  const head = records?.[0]?.map((name) => name.trim().toLowerCase()) ?? [];
  const at = (name: (typeof COLUMNS)[number]) => head.indexOf(name);
  if (!records || at("title") < 0) throw new Error(NOT_TASKS);
  const broken: number[] = [];
  const found: Found[] = [];
  records.slice(1).forEach((record, index) => {
    const row = index + 2;
    if (record.every((cell) => !cell)) return;
    if (record.length !== head.length) {
      broken.push(row);
      return;
    }
    const cell = (name: (typeof COLUMNS)[number]) => unescapeCell(record[at(name)] ?? "");
    if (at("version") >= 0 && Number(cell("version")) !== VERSION) throw new Error(NEWER);
    found.push({
      row,
      spaceId: cell("space_id"),
      name: cell("space_name"),
      title: cell("title"),
      note: cell("note"),
    });
  });
  return { found, broken };
}

function fromJson(text: string) {
  let file: { version?: unknown; tasks?: unknown } | null;
  try {
    file = JSON.parse(text);
  } catch {
    throw new Error(NOT_TASKS);
  }
  if (!Array.isArray(file?.tasks)) throw new Error(NOT_TASKS);
  if (file.version !== VERSION) throw new Error(NEWER);
  const broken: number[] = [];
  const found: Found[] = [];
  file.tasks.forEach((task: Record<string, unknown> | null, index) => {
    const row = index + 1;
    const { spaceId = "", spaceName = "", title, note = "" } = task ?? {};
    if (
      typeof spaceId !== "string" ||
      typeof spaceName !== "string" ||
      typeof title !== "string" ||
      typeof note !== "string"
    )
      broken.push(row);
    else found.push({ row, spaceId, name: spaceName, title, note });
  });
  return { found, broken };
}

/** Throws a sentence for the person when the text is no task file. */
export function readTasks(text: string): TaskFile {
  const plain = text.replace(/^\uFEFF/, "");
  const { found, broken } = /^\s*[{[]/.test(plain) ? fromJson(plain) : fromCsv(plain);
  const groups = new Map<string, FileGroup>();
  for (const { spaceId, name, row, title, note } of found) {
    const key = JSON.stringify([spaceId, name]);
    const group = groups.get(key) ?? { spaceId, name, rows: [] };
    group.rows.push({ row, title, note });
    groups.set(key, group);
  }
  return { groups: [...groups.values()], broken };
}
