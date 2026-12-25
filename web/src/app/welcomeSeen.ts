import { commands } from "@/core/commands";

/**
 * The host keeps "seen" with its settings, so the dialog shows once per
 * installation, in the window and in every browser. `closedAt` is the settings
 * revision at which this page closed it: the page does not wait for the host,
 * and a later "show again" (a newer revision) opens it once more. It stays
 * away while an agent asks for a decision.
 */
export function welcomeOpen(
  host: { welcomeSeen?: boolean; revision?: number } | undefined,
  closedAt: number | null,
  asking: boolean,
): boolean {
  return (
    host?.welcomeSeen === false && (host.revision ?? 0) !== closedAt && !asking
  );
}

/** Marks the dialog seen or unseen on the host. A device that may not is left as it is. */
export function setWelcomeSeen(seen: boolean): void {
  void commands.settingsUpdate({ welcomeSeen: seen }, true).catch(() => {});
}
