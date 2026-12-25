import { isTauri } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

const COPY_TIMEOUT_MS = 3000;

// All native text copies in this webview compete for the same clipboard.
export let pendingNativeWrite: Promise<string> | null = null;

// A stalled selection or path lookup must not block unrelated copies.
async function resolveClipboardText(source: Promise<string>): Promise<string> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<null>((resolve) => {
    timer = setTimeout(resolve, COPY_TIMEOUT_MS, null);
  });
  try {
    const text = await Promise.race([source, deadline]);
    if (!text) throw new Error("Clipboard text is unavailable");
    return text;
  } finally {
    clearTimeout(timer);
  }
}

type CopyOptions = {
  isCurrent?: () => boolean;
  // A rich copy writes both HTML and text, but the terminal needs only the text.
  write?: (text: string) => Promise<void>;
};

/**
 * Plain HTTP on a private address has no async clipboard: the browser's copy
 * command still delivers the text through one copy event, without moving the
 * focus or touching the page selection.
 */
function browserCopyCommand(value: string): void {
  if (
    typeof document === "undefined" ||
    typeof document.execCommand !== "function"
  ) {
    throw new Error("Clipboard is unavailable");
  }
  let delivered = false;
  const onCopy = (event: Event) => {
    const data = (event as ClipboardEvent).clipboardData;
    if (!data) return;
    data.setData("text/plain", value);
    event.preventDefault();
    delivered = true;
  };
  document.addEventListener("copy", onCopy);
  let copied = false;
  try {
    copied = document.execCommand("copy");
  } catch {
    copied = false;
  } finally {
    document.removeEventListener("copy", onCopy);
  }
  if (!copied || !delivered) throw new Error("Clipboard is unavailable");
}

async function writeBrowserClipboard(value: string): Promise<void> {
  const clipboard =
    typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (clipboard?.writeText) {
    try {
      await clipboard.writeText(value);
      return;
    } catch {
      // A refused write may still be allowed by the browser's copy command.
    }
  }
  browserCopyCommand(value);
}

/** Keep main-window clipboard writes in the order the user requested them. */
export async function writeClipboardText(
  source: string | Promise<string>,
  options?: CopyOptions,
): Promise<void> {
  const native = isTauri();
  const text =
    typeof source === "string" ? source : resolveClipboardText(source);
  const write = async (previous: Promise<string> | null) => {
    let value: string;
    if (!previous && typeof text === "string") {
      // Invoke the browser clipboard while the user gesture is still active.
      value = text;
    } else {
      // Observe a failed lookup immediately, but never overtake an older copy.
      const [, result] = await Promise.allSettled([previous, text]);
      if (result.status === "rejected") throw result.reason;
      value = result.value;
    }
    if (options?.isCurrent && !options.isCurrent())
      throw new Error("Copy source is no longer available");
    if (options?.write) await options.write(value);
    else if (native) await writeText(value);
    else await writeBrowserClipboard(value);
    return value;
  };
  if (!native) {
    await write(null);
    return;
  }
  const pending = write(pendingNativeWrite);
  pendingNativeWrite = pending;
  try {
    await pending;
  } finally {
    if (pendingNativeWrite === pending) pendingNativeWrite = null;
  }
}
