export const SPACE_WINDOW_PREFIX = "space-";

export function spaceWindowLabel(spaceId: string): string {
  return `${SPACE_WINDOW_PREFIX}${spaceId}`;
}

export function spaceIdFromWindowLabel(label: string): string | null {
  if (!label.startsWith(SPACE_WINDOW_PREFIX)) return null;
  const id = label.slice(SPACE_WINDOW_PREFIX.length);
  return id.length > 0 ? id : null;
}

export function isRemoteWindowLabel(label: string): boolean {
  return label.startsWith("remote-");
}

export function relayDeviceId(label: string): string | null {
  if (!isRemoteWindowLabel(label)) return null;
  const device = label.slice("remote-".length).split("-")[0];
  return device || null;
}

export function isHomeWindow(label: string): boolean {
  return label === "main" || isRemoteWindowLabel(label);
}

export function isSpaceWindow(label: string): boolean {
  return spaceIdFromWindowLabel(label) !== null;
}

export function visibleSpacesForWindow<T extends { id: string }>(
  spaces: readonly T[],
  windowLabel: string,
): T[] {
  const own = spaceIdFromWindowLabel(windowLabel);
  if (own === null) return [...spaces];
  return spaces.filter((s) => s.id === own);
}

export type OpenInWindowPlan =
  | { kind: "focus"; windowLabel: string }
  | { kind: "open"; spaceId: string; from: string; to: string }
  | null;

export function planOpenInWindow(
  space: { spaceId: string; view: string | null | undefined },
  currentWindowLabel: string,
): OpenInWindowPlan {
  const host = space.view ?? "main";
  if (host !== currentWindowLabel) return { kind: "focus", windowLabel: host };
  if (currentWindowLabel !== "main") return null;
  return {
    kind: "open",
    spaceId: space.spaceId,
    from: currentWindowLabel,
    to: spaceWindowLabel(space.spaceId),
  };
}

export function pickFallbackSpace<
  T extends { id: string; view?: string | null },
>(spaces: readonly T[], spaceId: string, windowLabel: string): string | null {
  const other = spaces.find(
    (s) => s.id !== spaceId && (s.view ?? "main") === windowLabel,
  );
  return other?.id ?? null;
}

export function canOpenInWindow(plan: { fallbackSpaceId: string | null }) {
  return plan.fallbackSpaceId !== null;
}

export function ownSpaceShownElsewhere(
  windowLabel: string,
  spaces: readonly { id: string; view?: string | null }[],
): boolean {
  const own = spaceIdFromWindowLabel(windowLabel);
  if (own === null) return false;
  const space = spaces.find((s) => s.id === own);
  return !space || (space.view ?? "main") !== windowLabel;
}

export function planLastShellExit(
  windowLabel: string,
): "close-window" | "close-tab-then-window" {
  return isSpaceWindow(windowLabel) ? "close-tab-then-window" : "close-window";
}

export function describeSpaceHost(
  host: string,
  devices: readonly { id: string; name: string }[] = [],
  windowLabel = "",
): string {
  if (host === "main") return "in the host's main window";
  const deviceId = relayDeviceId(host);
  if (deviceId) {
    if (deviceId === relayDeviceId(windowLabel)) {
      return "in another tab on this browser";
    }
    const device = devices.find((d) => d.id === deviceId);
    return `on ${device ? device.name : "another device"}`;
  }
  return "in a focus window";
}