import { remoteContextKey } from "@/core/remoteWorkspace";
import { createSignal } from "solid-js";
import type { Scope } from "./attachments/transfer";

// The same question can be open in the chat and on its card. The lock must
// take effect before Solid publishes disabled controls and outlive either view.
const pending = new Set<string>();
const [inFlight, publish] = createSignal(new Set<string>());
export function delivery(scope: Scope, about: string) {
  const context = remoteContextKey();
  const key = JSON.stringify([
    context,
    scope.spaceId,
    scope.activationEpoch,
    about,
  ]);
  const current = () => remoteContextKey() === context;
  return {
    current,
    busy: () => inFlight().has(key),
    locked: () => pending.has(key),
    begin() {
      if (!current() || pending.has(key)) return false;
      pending.add(key);
      publish(new Set(pending));
      return true;
    },
    end() {
      pending.delete(key);
      publish(new Set(pending));
    },
  };
}
