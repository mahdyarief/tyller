import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { WorkerRequest } from "../WorkerPanel";

const source = readFileSync(
  resolve(
    import.meta.dirname,
    "../../../../../src-tauri/src/modules/workspace_state/worker_request.rs",
  ),
  "utf8",
);
const body = /struct Member \{([\s\S]*?)\n\}/.exec(source)?.[1] ?? "";

/** The fields of the host's Member, read from its source, as they are sent. */
export const HOST_KEYS = [...body.matchAll(/^ {4}pub (\w+):/gm)].map((m) =>
  m[1].replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()),
);

/** Every host to panel only field that the host's member_view adds. */
export const DISPLAY_FIELDS = {
  command: "claude --go",
  conversation: "new" as const,
  previous: "old",
  tools: true,
};

/** Refuses a member with a field the host does not know, as the host does. */
export function refuseUnknown(request: WorkerRequest) {
  if (request.kind !== "reserve" && request.kind !== "approve") return;
  for (const member of request.members)
    for (const key of Object.keys(member))
      if (!HOST_KEYS.includes(key)) throw new Error("invalid_request");
}
