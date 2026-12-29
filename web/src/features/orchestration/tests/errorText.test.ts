import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";
import { errorText } from "../approveGroup";

const GENERAL = "That did not work. Try again.";
const HOST = resolve(
  import.meta.dirname,
  "../../../../../src-tauri/src/modules",
);

/** Files whose errors reach the panel through orchestration_workers. */
const FILES = [
  "agent_adapters/mod.rs",
  "agent_command.rs",
  "pty/worker.rs",
  "workspace_state/skill_import.rs",
  "workspace_state/task_list.rs",
  "workspace_state/task_list/create.rs",
  "workspace_state/task_list/text.rs",
  "workspace_state/team_store.rs",
  "workspace_state/worker_host.rs",
  "workspace_state/worker_host/actions.rs",
  "workspace_state/worker_host/approve.rs",
  "workspace_state/worker_host/auto_start.rs",
  "workspace_state/worker_host/board.rs",
  "workspace_state/worker_host/board/cleanup.rs",
  "workspace_state/worker_host/board/transfer.rs",
  "workspace_state/worker_host/caller.rs",
  "workspace_state/worker_host/changes.rs",
  "workspace_state/worker_host/continuation.rs",
  "workspace_state/worker_host/continuation/leave.rs",
  "workspace_state/worker_host/coordinator.rs",
  "workspace_state/worker_host/coordinator/start.rs",
  "workspace_state/worker_host/delegation.rs",
  "workspace_state/worker_host/delegation/auto.rs",
  "workspace_state/worker_host/delegation/calls.rs",
  "workspace_state/worker_host/delegation/dispatch.rs",
  "workspace_state/worker_host/delegation/proposals.rs",
  "workspace_state/worker_host/delegation/replies.rs",
  "workspace_state/worker_host/execute.rs",
  "workspace_state/worker_host/execute/review.rs",
  "workspace_state/worker_host/files.rs",
  "workspace_state/worker_host/panel_topic.rs",
  "workspace_state/worker_host/reserve.rs",
  "workspace_state/worker_host/tasks.rs",
  "workspace_state/worker_host/tasks/disk.rs",
  "workspace_state/worker_host/tasks/lists.rs",
  "workspace_state/worker_host/tasks/retention.rs",
  "workspace_state/worker_host/tasks/runs.rs",
  "workspace_state/worker_host/typing.rs",
  "workspace_state/worker_request.rs",
  "workspace_state/worker_roles.rs",
  "workspace_state/worker_tabs.rs",
];
const TEXT = '"((?:[^"\\\\]|\\\\[\\s\\S])*)"';
/** The places where the host writes an error as a text in its source. */
const PLACES = [
  `(?:\\bErr|\\bok_or|\\bmap_err)\\(\\s*(?:\\|[^|]*\\|\\s*)?${TEXT}`,
  `TaskError::new\\(\\s*${TEXT}`,
  `\\bconst\\s+(?:STILL_RUNNING|NOT_REMOVED|CHANGED)\\s*:\\s*&str\\s*=\\s*${TEXT}`,
];
/** The error types whose code or text the host sends. */
const TYPES = [
  ["agent_adapters/mod.rs", /impl fmt::Display for AdapterError[\s\S]*?\n\}/],
  ["agent_command.rs", /impl ResolveError[\s\S]*?\n\}/],
  ["agent_command.rs", /impl std::fmt::Display for ResolveError[\s\S]*?\n\}/],
  ["agent_tasks/mod.rs", /pub const fn code[\s\S]*?\n {4}\}/],
] as const;

const read = (file: string) => readFileSync(resolve(HOST, file), "utf8");
const find = (source: string, places: string[]) =>
  places.flatMap((place) =>
    [...source.matchAll(new RegExp(place, "g"))].map((match) =>
      match[1].replace(/\\\n\s*/g, "").replace(/\\"/g, '"'),
    ),
  );

/** Every error text in the host's sources, read as the host sends it. */
const hostErrors = () => [
  ...FILES.flatMap((file) =>
    find(
      read(file).split(/^#\[cfg\(test\)\]\n(?:pub\S* )?mod \w+ \{/m)[0],
      PLACES,
    ),
  ),
  ...TYPES.flatMap(([file, part]) =>
    find(part.exec(read(file))?.[0] ?? "", [`=> \\{?\\s*${TEXT}`]),
  ),
];

/** Texts that are not a plain literal at the place that returns them. */
const BUILT = [
  "spawn_not_recorded",
  "This review expired after 10 minutes. Choose Edit draft and review it again.",
  "unknown_agent: This agent is not in Settings > CLI Agents, or it is turned off.",
  "workspace has not booted",
];

it("has a clear sentence for every error the host can send to the panel", () => {
  const errors = new Set([...hostErrors(), ...BUILT]);
  // The scan itself must keep finding each kind of place.
  for (const known of [
    "stale_context",
    "note_required",
    "approval_expired",
    "CLI unavailable",
    "Cannot save team settings",
  ])
    expect([...errors]).toContain(known);
  expect([...errors].some((e) => e.startsWith("The old worker's"))).toBe(true);

  const unclear = [...errors].filter((message) => {
    // The desktop gets the text itself, a browser gets it inside "forbidden".
    const texts = [
      errorText(message),
      errorText(new Error(message)),
      errorText({ code: "forbidden", message }),
    ];
    return texts.some(
      (text) =>
        text === GENERAL || !/^[A-Z].*\.$/s.test(text) || text !== texts[0],
    );
  });
  expect(unclear).toEqual([]);
});

it("keeps the host's own sentence and hides its code", () => {
  const still =
    "The old worker's process did not end, so its follow-up was not started. Review the task again to start it as a new conversation.";
  expect(errorText({ code: "forbidden", message: still })).toBe(still);
  expect(errorText({ code: "unknown_code", message: still })).toBe(still);
  expect(errorText({ code: "forbidden", message: "stale_context" })).toBe(
    "This task changed meanwhile. Choose again.",
  );
  expect(
    errorText(
      "unknown_agent: This agent is not in Settings > CLI Agents, or it is turned off.",
    ),
  ).toBe("This agent is not in Settings > CLI Agents, or it is turned off.");
  // The panel shows a stored text again: it must stay the same.
  expect(errorText(errorText("queue_full"))).toBe(errorText("queue_full"));
});

it("never shows raw technical text", () => {
  for (const message of [
    "No such file or directory (os error 2)",
    "Cannot write /tmp/x.json: Permission denied (os error 13).",
    "missing field `runId` at line 1 column 20",
    'Io(Custom { kind: Other, error: "x" })',
    "orchestration_workers failed (HTTP 500)",
    "Cannot read properties of undefined (reading 'x')",
    "some_new_code",
  ])
    for (const error of [message, { code: "forbidden", message }])
      expect(errorText(error)).toBe(GENERAL);
});
