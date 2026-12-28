// @vitest-environment jsdom

import type { ChatSnapshot_Serialize as Snapshot } from "@/core/bindings";
import { render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { expect, it } from "vitest";
import { Announcement } from "./Announcement";
import { record, reply } from "./fixtures";

it("announces new outcomes once and stays quiet on load, chunks and reconnect", () => {
  function snapshot(seq: number, state: Snapshot["state"]): Snapshot {
    const row = record(seq, "chunk", true);
    if (state) row.item = { kind: "turn", state, reason: null };
    return reply({ change: { activationEpoch: 4, generation: 2, revision: seq }, page: { records: [row], nextBefore: null } }).snapshot;
  }
  const [current, update] = createSignal<Snapshot | undefined>(snapshot(1, "completed"));
  const { container } = render(() => <Announcement snapshot={current()} />);
  expect(container.textContent).toBe("");
  for (const [seq, state, message] of [
    [2, null, ""], [3, null, ""], [4, "awaitingApproval", "approval"],
    [5, "failed", "failed"], [6, "completed", "complete"], [6, "completed", ""],
  ] as const) {
    update(snapshot(seq, state));
    flush();
    if (message) expect(container.textContent).toContain(message);
    else expect(container.textContent).toBe("");
  }
  update(undefined);
  flush();
  update(snapshot(7, "completed"));
  flush();
  expect(container.textContent).toBe("");
});
