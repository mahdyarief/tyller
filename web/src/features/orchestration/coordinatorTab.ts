import { createContext, createSignal } from "solid-js";

export const OpenCoordinator = createContext<() => (() => void) | undefined>(
  () => undefined,
);

// An opaque preview address survives workspace save/hydrate. Never navigate to it.
export const coordinatorUrl = "tyller://Coordinator";

export function isCoordinator(tab?: { kind: string; url?: string | null }) {
  return tab?.kind === "preview" && tab.url === coordinatorUrl;
}

export type Place = { spaceId: string; activationEpoch: number };
export const [visibleChat, showChat] = createSignal<
  Place & { id: string; revision: number; locating?: boolean }
>();
type Destination = Place & { revision: number; until: number };
export const [pendingTurn, publishTurn] = createSignal<Destination>();

// The tab may already be open, or it may mount after the bell click.
export function openTurn({
  spaceId,
  activationEpoch,
  revision,
}: Place & { revision: number }) {
  publishTurn({
    spaceId,
    activationEpoch,
    revision,
    until: Date.now() + 10000,
  });
}
