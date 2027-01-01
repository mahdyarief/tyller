import { expect, it, vi } from "vitest";
import { expand, fetchWindow, mergeWindow } from "./delta";
import { record, reply } from "./fixtures";
import { prepend } from "./history";

function answer(seq: number, text: string) {
  const row = record(seq, text, true);
  if (row.item.kind === "assistant") row.item.batch = seq;
  return row;
}
const base = reply({
  change: { activationEpoch: 4, generation: 2, revision: 4 },
  page: { records: [record(3, "intro"), answer(4, "Jawaban 🌴")], nextBefore: 3 },
}).snapshot;
const update = {
  ...reply({
    change: { ...base.change, revision: 6 },
    page: { records: [record(5, "middle"), answer(6, " selesai")], nextBefore: 3 },
  }),
  cursor: "next",
  delta: { base: "previous", keep: [3], prefix: [4, 6] as [number, number] },
};

it("replaces a cumulative batch without losing an older concurrent page", () => {
  const page = expand(base, "previous", update)?.page;
  if (!page) throw Error();
  expect(page.records.map(r => r.seq)).toEqual([3, 5, 6]);
  expect(page.records[2]).toEqual(answer(6, "Jawaban 🌴 selesai"));
  const older = { records: [record(1, "old"), record(2, "older")], nextBefore: null };
  const first = mergeWindow(prepend(base.page, older, 3), page);
  expect(first).toEqual(prepend(mergeWindow(base.page, page), older, 3));
  expect(first.records.map(r => r.seq)).toEqual([1, 2, 3, 5, 6]);
  expect(expand(base, "previous", update)?.page).toEqual(page);
});

it("keeps the shape of a settled answer for the rebuilt text", () => {
  const shape = { version: 1, total: 1, steps: [{ label: "Read", at: 11 }], answer: { start: 11, end: 18 } };
  const settled = answer(6, " selesai");
  if (settled.item.kind === "assistant") Object.assign(settled.item, { partial: false, shape });
  const next = { ...update, snapshot: { ...update.snapshot, page: { records: [record(5, "middle"), settled], nextBefore: 3 } } };
  const item = expand(base, "previous", next)?.page.records.at(-1)?.item;
  if (item?.kind !== "assistant") throw Error();
  expect(item.shape).toEqual(shape);
  expect(item.text.slice(shape.answer.start)).toBe("selesai");
});

it("resyncs on a missing base, rejects duplicates and starts reconnects with a snapshot", async () => {
  expect(expand(base, "wrong", update)).toBeUndefined();
  expect(expand(base, "previous", { ...update, delta: { ...update.delta, keep: [3, 3] } })).toBeUndefined();
  const request = vi.fn().mockResolvedValueOnce(update).mockResolvedValue(reply());
  await fetchWindow(request, base, "wrong");
  await fetchWindow(request);
  expect(request.mock.calls).toEqual([[{ kind: "updates", cursor: "wrong" }], [{ kind: "snapshot" }], [{ kind: "snapshot" }]]);
});
