import { useTopic } from "@/core/state";
import { createEffect, onCleanup, onSettled, untrack } from "solid-js";
import { type BoardReply, type BoardSpace, isDenied } from "./boardRequests";
import type { SpaceBoard } from "./boardState";

/** Changes this close together are read once. */
const BURST_MS = 150;
/** A failed read is tried again after this, then after twice as long each time. */
const RETRY_MS = 5000;
const RETRY_MAX_MS = 60_000;

/** Follows one activation of one Space until its owner is disposed. */
export function followSpace(
  space: BoardSpace,
  read: (space: BoardSpace) => Promise<BoardReply>,
  report: (key: string, board: SpaceBoard | undefined) => void,
) {
  let alive = true;
  let reading = false;
  let again = false;
  let dropped = false;
  let failures = 0;
  let generation = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let board: SpaceBoard = { space, refresh, adopt };
  const show = (next: Partial<SpaceBoard>) => {
    if (!alive) return;
    board = { ...board, ...next };
    report(space.key, board);
  };

  /** The host numbers its replies, so one that comes late changes nothing. */
  function adopt(reply: BoardReply) {
    if (!(reply.generation > generation)) return;
    generation = reply.generation;
    show({ reply, problem: undefined, readAt: Date.now() });
  }

  function refresh() {
    timer ??= setTimeout(() => {
      timer = undefined;
      void load();
    }, BURST_MS);
  }

  async function load() {
    if (reading) {
      again = true;
      return;
    }
    clearTimeout(retry);
    reading = true;
    dropped = false;
    let reply: BoardReply | undefined;
    let error: unknown;
    try {
      reply = await read(space);
    } catch (reason) {
      error = reason;
    }
    reading = false;
    if (!alive) return;
    if (reply) {
      failures = 0;
      // Asked before the Space lost its rows: the next read decides.
      if (!dropped) adopt(reply);
    } else if (isDenied(error)) {
      failures = 0;
      show({ reply: undefined, problem: "denied" });
    } else {
      show({ problem: "failed" });
      retry = setTimeout(load, Math.min(RETRY_MAX_MS, RETRY_MS * 2 ** failures++));
    }
    if (again) {
      again = false;
      refresh();
    }
  }

  // Subscribed before the first read, so no change falls in between.
  const topic = useTopic(`workers:${space.spaceId}`) as {
    value?: { activationEpoch: number; revision: number };
  };
  const revision = () =>
    topic.value?.activationEpoch === space.activationEpoch
      ? topic.value.revision
      : undefined;
  let seen = untrack(revision);
  createEffect(
    () => ({ next: revision(), gone: !topic.value }),
    ({ next, gone }) => {
      if (next === seen) return;
      seen = next;
      if (next === undefined) {
        // Turned off or no longer granted: nothing stays until a read allows it.
        dropped = true;
        show({ reply: undefined, problem: undefined });
      }
      if (next !== undefined || gone) refresh();
    },
  );
  onSettled(() => {
    show({});
    void load();
  });
  onCleanup(() => {
    alive = false;
    clearTimeout(timer);
    clearTimeout(retry);
    report(space.key, undefined);
  });
}
