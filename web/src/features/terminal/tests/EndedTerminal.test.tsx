import { expect, it } from "vitest";
import { endedText, type WorkerEnd } from "../EndedTerminal";

const at = new Date(2026, 0, 2, 14, 27).getTime();
const end = (by: WorkerEnd["by"], reported = false): WorkerEnd => ({
  tabId: 1,
  pane: 2,
  runId: "r",
  by,
  reported,
  at,
});

it.each([
  [end("coordinator"), "Worker stopped by the coordinator at 14:27"],
  [end("person"), "Worker stopped by you at 14:27"],
  [end("followup"), "Worker stopped at 14:27 for its next task"],
  [end("itself"), "Worker ended without a report at 14:27"],
  [end("itself", true), "Worker ended at 14:27, after its report"],
  [undefined, "This terminal ended"],
])("says in plain words what happened: %#", (value, text) => {
  expect(endedText(value)).toBe(text);
});
