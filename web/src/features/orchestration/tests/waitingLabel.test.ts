import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";
import { ATTENTION_LABEL, needsYou } from "../waitingLabel";

it("names every state as the bell of the host does", () => {
  const host = readFileSync(
    join(
      import.meta.dirname,
      "../../../../../src-tauri/src/modules/workspace_state/worker_host/notices.rs",
    ),
    "utf8",
  );
  for (const name of Object.values(ATTENTION_LABEL))
    expect(host, name).toContain(`"${name}"`);
});

it("counts a failure as work for the person until the task is closed", () => {
  expect(needsYou({ status: "waiting", attention: "failed" })).toBe(true);
  expect(needsYou({ status: "needs_you" })).toBe(true);
  expect(needsYou({ status: "waiting", attention: "review" })).toBe(false);
  expect(needsYou({ status: "done", attention: "failed" })).toBe(false);
});
