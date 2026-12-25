/** The monitor: the light, phone-friendly view of the host's terminals. */
export const MONITOR_URL = "/monitor";

/** Gets the page ready to leave; false keeps it here. */
type Handler = () => Promise<boolean>;

let handler: Handler | null = null;
let leaving = false;

/**
 * The app registers what must happen before the page leaves for the monitor:
 * its spaces go back to the host's main window, so their terminals keep
 * running and the monitor lists them.
 */
export function setLeaveToMonitorHandler(next: Handler): () => void {
  handler = next;
  return () => {
    if (handler === next) handler = null;
  };
}

export async function leaveToMonitor(
  navigate: (url: string) => void = (url) => window.location.assign(url),
): Promise<boolean> {
  if (leaving) return false;
  leaving = true;
  try {
    const ready = handler ? await handler() : true;
    if (ready) navigate(MONITOR_URL);
    return ready;
  } catch (e) {
    console.error("[tyller] could not leave for the monitor:", e);
    return false;
  } finally {
    leaving = false;
  }
}
