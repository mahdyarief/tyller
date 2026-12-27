import { invoke } from "@tauri-apps/api/core";
import type { StateTransport } from "./stream";
import {
  AccessDenied,
  InvalidTopic,
  StreamExpired,
} from "./streamErrors";

const DENIED = new Set(
  "unauthenticated unassigned forbidden grant_changed session_superseded not_found".split(
    " ",
  ),
);

async function call(cmd: string, args: Record<string, unknown>) {
  try {
    return await invoke(cmd, args);
  } catch (error) {
    const value = error as { code?: unknown; message?: unknown };
    const code = value && typeof value === "object" ? value.code : "";
    const message =
      typeof error === "string" ? error : ((error as Error)?.message ?? "");
    if (code === "stream_expired" || message === "state stream is closed")
      throw new StreamExpired();
    if (code === "invalid_topic" || message === "invalid state topic")
      throw new InvalidTopic();
    if (DENIED.has(String(code))) throw new AccessDenied(String(code));
    throw error;
  }
}

/** The space the host last named as the one this page shows. */
let shownSpace: string | undefined;

/** A listed space may be refused; the one the page shows still ends it. */
function mayBeRefused(topic: string) {
  if (/^(explorer|workers|chat):/.test(topic)) return true;
  return (
    topic.startsWith("space:") &&
    shownSpace !== undefined &&
    topic !== `space:${shownSpace}`
  );
}

/** Remote `/app/` state transport: table commands through POST /api/app/invoke. */
export const remoteStateTransport: StateTransport = {
  async open() {
    shownSpace = undefined;
    const token = await call("state_stream_open", {});
    if (typeof token !== "string" || token.length === 0)
      throw new Error("state_stream_open returned no token");
    return token;
  },
  async subscribe(topic, token) {
    try {
      await call("state_subscribe", { topic, token });
    } catch (error) {
      if (
        // One refused panel must not end the stream of the whole page.
        mayBeRefused(topic) &&
        error instanceof AccessDenied &&
        error.code === "not_found"
      )
        throw new InvalidTopic();
      throw error;
    }
  },
  async unsubscribe(topic, token) {
    await call("state_unsubscribe", { topic, token });
  },
  async poll(token, since) {
    const body = await call("state_poll", { token, since });
    const { frames } = (body ?? {}) as {
      frames?: { topic: string; data?: { activeId?: string } | null }[];
    };
    const workspace = frames?.find((frame) => frame.topic === "workspace");
    if (workspace) shownSpace = workspace.data?.activeId;
    return body;
  },
};
