import { createEffect, createSignal, onCleanup } from "solid-js";
import { type Place, pendingTurn, publishTurn } from "../coordinatorTab";
import { chatRequest } from "./chatRequest";

export function chatSelection(place: Place) {
  const [id, setId] = createSignal<string>();
  const [error, setError] = createSignal("");
  const [locating, setLocating] = createSignal(false);
  let serial = 0;
  function select(next: string, automatic = false) {
    // Initial Home can finish loading before the clicked turn is located.
    // Only manual navigation supersedes a pending bell click.
    if (automatic) {
      setId((current) => current ?? next);
      return;
    }
    serial++;
    setLocating(false);
    setError("");
    setId(next);
  }
  onCleanup(() => {
    serial++;
  });
  createEffect(pendingTurn, (row) => {
    if (
      !row ||
      row.until < Date.now() ||
      place.spaceId !== row.spaceId ||
      place.activationEpoch !== row.activationEpoch
    )
      return;
    publishTurn(undefined);
    if (!row.revision) return;
    setLocating(true);
    setError("");
    const key = ++serial;
    void chatRequest(row, { kind: "locateTurn", seq: row.revision })
      .then((reply) => {
        if (key !== serial) return;
        if (row.until < Date.now()) throw Error();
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
  return { id, select, error, locating };
}
