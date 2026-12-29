import { expect, it } from "vitest";
import type { TransferTask } from "../boardRequests";
import { escapeCell, readTasks, unescapeCell, writeTasks } from "../transfer";

const space = { spaceId: "a", name: "=Alpha, \"one\"" };
const texts = [
  "Plain",
  "=HYPERLINK(\"http://x\")",
  "+1",
  "-1",
  "@SUM(A1)",
  "\tTab",
  "＝1",
  "'=quoted",
  "''=twice",
  "'only a quote",
  "a, b; \"c\"",
  "two\r\nlines",
  "日本語 🙂",
  "",
  " padded ",
];
const tasks: TransferTask[] = texts.map((title, at) => ({
  id: at + 1,
  title,
  note: texts[texts.length - 1 - at],
  status: "done",
  createdAt: 0,
  updatedAt: 1_700_000_000_000,
  links: ["#1", "983618b"],
}));
const pairs = tasks.map(({ title, note }) => [title, note]);

it.each(["csv", "json"] as const)("reads its own %s back without any change", (format) => {
  const { groups, broken } = readTasks(writeTasks(format, [{ space, tasks }]));
  expect(broken).toEqual([]);
  expect(groups).toHaveLength(1);
  expect(groups[0]).toMatchObject(space);
  expect(groups[0].rows.map(({ title, note }) => [title, note])).toEqual(pairs);
});

it("leaves no cell that a spreadsheet would run", () => {
  for (const text of texts) {
    expect(escapeCell(text)).not.toMatch(/^[=+\-@\t\r\n＝]/);
    expect(unescapeCell(escapeCell(text))).toBe(text);
  }
  const [head, ...lines] = writeTasks("csv", [{ space, tasks }]).split("\r\n");
  expect(head).toBe("\uFEFFversion,space_id,space_name,task_id,title,note,status,created_at,updated_at,links");
  expect(lines[0]).toBe(
    `1,a,"'=Alpha, ""one""",1,Plain, padded ,done,1970-01-01T00:00:00.000Z,2023-11-14T22:13:20.000Z,#1 983618b`,
  );
});

it("reads what a spreadsheet saved again, with semicolons and empty rows", () => {
  const { groups, broken } = readTasks("Title;Note\r\nOne;a, b\r\n;\r\nToo;many;cells\r\nLast;");
  expect(broken).toEqual([4]);
  expect(groups).toEqual([
    { spaceId: "", name: "", rows: [{ row: 2, title: "One", note: "a, b" }, { row: 5, title: "Last", note: "" }] },
  ]);
});

it("keeps the Spaces of a file apart, also with the same name", () => {
  const { groups } = readTasks(
    writeTasks("json", [
      { space: { spaceId: "a", name: "Same" }, tasks: tasks.slice(0, 1) },
      { space: { spaceId: "b", name: "Same" }, tasks: tasks.slice(0, 2) },
    ]),
  );
  expect(groups.map(({ spaceId, rows }) => [spaceId, rows.length])).toEqual([["a", 1], ["b", 2]]);
});

it("refuses other files with a sentence and drops broken rows", () => {
  for (const text of ["", "a,b\n1,2", '{"version":1}', "{", "[]", 'title\n"never closed'])
    expect(() => readTasks(text)).toThrow("not a task file");
  for (const text of ['{"version":2,"tasks":[]}', "version,title\n2,A"])
    expect(() => readTasks(text)).toThrow("newer version");
  const { groups, broken } = readTasks(
    '{"version":1,"tasks":[null,{"title":5},{"title":"A","__proto__":{"x":1},"status":"done"},{"title":"B","note":{}}]}',
  );
  expect(broken).toEqual([1, 2, 4]);
  expect(groups[0].rows).toEqual([{ row: 3, title: "A", note: "" }]);
  expect(({} as { x?: number }).x).toBeUndefined();
});
