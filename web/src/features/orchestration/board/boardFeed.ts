import { useTopic } from "@/core/state";
import { createEffect, onCleanup, onSettled, untrack } from "solid-js";
import { type BoardReply, type BoardSpace, isDenied } from "./boardRequests";
import type { SpaceBoard } from "./boardState";

/** Changes this close together are read once. */
const BURST_MS = 150;

/**
 * Follows one activation of one Space until its owner is disposed. Reads run
 * one after another, so an older reply can never replace a newer one.
 */
export function followSpace(
  space: BoardSpace,
  read: (space: BoardSpace) => Promise<BoardReply>,
  report: (key: string, board: SpaceBoard | undefined) => void,
) {
  let alive = true;
  let reading = false;
  let again = false;
  let adopted = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let board: SpaceBoard = { space, refresh, adopt };
  const show = (next: Partial<SpaceBoard>) => {
    if (!alive) return;
    board = { ...board, ...next };
    report(space.key, board);
  };

  function adopt(reply: BoardReply) {
    adopted++;
    show({ reply, problem: undefined });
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
    reading = true;
    const before = adopted;
    let next: Partial<SpaceBoard>;
    try {
      next = { reply: await read(space), problem: undefined };
    } catch (error) {
      next = isDenied(error)
        ? { reply: undefined, problem: "denied" }
        : { problem: "failed" };
    }
    reading = false;
    if (!alive) return;
    // An added task overtook this reply, which may not hold it yet.
    if (before === adopted) show(next);
    else again = true;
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
  createEffect(revision, (next) => {
    if (next === seen) return;
    seen = next;
    if (next !== undefined) refresh();
  });
  onSettled(() => {
    show({});
    void load();
  });
  onCleanup(() => {
    alive = false;
    clearTimeout(timer);
    report(space.key, undefined);
  });
}
