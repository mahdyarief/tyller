import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import type { AgentFocus_Deserialize } from "@/core/commands";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";

export type OsNotificationResult = "requested" | "denied" | "failed";

let granted = false;

async function ensurePermission(): Promise<boolean> {
  // Cache only the positive result so an OS-level settings change can be
  // observed on a later attempt after a denied check.
  if (granted) return true;
  let ok = await isPermissionGranted();
  if (!ok) ok = (await requestPermission()) === "granted";
  granted = ok;
  return ok;
}

export async function osNotify(
  title: string,
  body: string,
): Promise<OsNotificationResult> {
  if (isRemoteWorkspace()) {
    try {
      const WebNotif = globalThis.Notification;
      if (!WebNotif) return "failed";
      let perm = WebNotif.permission;
      if (perm === "default") {
        perm = await WebNotif.requestPermission();
      }
      if (perm !== "granted") return "denied";
      new WebNotif(title, { body });
      return "requested";
    } catch {
      return "failed";
    }
  }
  try {
    if (!(await ensurePermission())) return "denied";
    sendNotification({ title, body });
    return "requested";
  } catch (e) {
    console.warn("[tyller] os notification failed:", e);
    return "failed";
  }
}

export async function testAgentOsNotification(
  withSound = true,
): Promise<OsNotificationResult> {
  const result = await osNotify(
    "Tyller notifications are working",
    "You will be notified when an agent needs your attention.",
  );
  if (result === "requested" && withSound) {
    const { playAgentNotificationSound } = await import("./sound");
    playAgentNotificationSound();
  }
  return result;
}

export function relativeNotificationTime(at: number): string {
  const minutes = Math.floor((Date.now() - at) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours}h ago` : `${Math.floor(hours / 24)}d ago`;
}

export function awayDuration(ms: number): string | undefined {
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 5) return;
  const hours = Math.floor(minutes / 60);
  return [hours && `${hours}h`, minutes % 60 && `${minutes % 60}m`]
    .filter(Boolean)
    .join(" ");
}

export function reportBrowserBellFocus(
  send: (focus: AgentFocus_Deserialize) => Promise<unknown>,
): () => void {
  let last: boolean | undefined;
  let queued = Promise.resolve();
  let disposed = false;
  const report = () => {
    const windowFocused = document.hasFocus() && !document.hidden;
    if (windowFocused === last) return;
    last = windowFocused;
    queued = queued
      .then(async () => {
        if (!disposed)
          await send({ windowFocused, visibleLeaves: [], focusedLeaf: null });
      })
      .catch((error) => console.error(error));
  };
  window.addEventListener("focus", report);
  window.addEventListener("blur", report);
  document.addEventListener("visibilitychange", report);
  report();
  return () => {
    disposed = true;
    window.removeEventListener("focus", report);
    window.removeEventListener("blur", report);
    document.removeEventListener("visibilitychange", report);
  };
}
