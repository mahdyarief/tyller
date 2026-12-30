import { createEffect, createSignal, onCleanup } from "solid-js";
import { chatRequest } from "./chatRequest";

type Place = { spaceId: string; activationEpoch: number };
type Destination = Place & { revision: number; until: number };
const [target, publish] = createSignal<Destination>();

// The tab may already be open, or it may mount after the bell click.
export function openTurn({
  spaceId,
  activationEpoch,
  revision,
}: Place & { revision: number }) {
  publish({ spaceId, activationEpoch, revision, until: Date.now() + 10000 });
}

export function chatSelection(place: Place) {
  const [id, setId] = createSignal<string>();
  const [error, setError] = createSignal("");
  let serial = 0;
  function select(next: string, automatic = false) {
    if (automatic && serial) return;
    serial++;
    setError("");
    setId(next);
  }
  onCleanup(() => {
    serial++;
  });
  createEffect(target, (row) => {
    if (
      !row ||
      row.until < Date.now() ||
      place.spaceId !== row.spaceId ||
      place.activationEpoch !== row.activationEpoch
    )
      return;
    publish(undefined);
    const key = ++serial;
    if (!row.revision) return;
    void chatRequest(row, { kind: "locateTurn", seq: row.revision })
      .then((reply) => {
        if (key !== serial) return;
        if (reply.kind !== "located" || !reply.chatId) throw Error();
        select(reply.chatId);
      })
      .catch(() => {
        if (key === serial)
          setError(
            "Couldn’t open this reply. Check your connection and reopen the notification.",
          );
      });
  });
  return { id, select, error };
}
