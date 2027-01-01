import { createSignal, onCleanup } from "solid-js";
import { parseOsc94, type TerminalProgress } from "./oscHandlers";

function cleanTerminalLabel(text: string, limit = 256) {
  return text
    .slice(0, limit)
    .replace(/[\p{Cc}\p{Cf}]/gu, "")
    .trim();
}

/** Local, short-lived UI only. Output cannot rename a tab, open a URL or invoke actions. */
export function createTerminalActivity() {
  const [title, setTitle] = createSignal("");
  const [note, setNote] = createSignal("");
  const [progress, setProgress] = createSignal<TerminalProgress | null>(null);
  let titleTimer: ReturnType<typeof setTimeout> | undefined;
  let noteTimer: ReturnType<typeof setTimeout> | undefined;
  let windowStart = -Infinity;
  let last = -Infinity;
  let previous = "";
  let count = 0;
  function reset() {
    previous = "";
    last = windowStart = -Infinity;
    count = 0;
    clearTimeout(noteTimer);
    clearTimeout(titleTimer);
    setTitle("");
    setNote("");
    setProgress(null);
  }
  onCleanup(reset);
  return {
    title,
    note,
    progress,
    reset,
    reportTitle(value: string) {
      const label = cleanTerminalLabel(value);
      if (label === title()) return;
      setTitle(label);
      clearTimeout(titleTimer);
      titleTimer = setTimeout(() => setTitle(""), 3500);
    },
    reportProgress: (value: string) => setProgress(parseOsc94(value)),
    notify(value: string) {
      const label = cleanTerminalLabel(value, 1024);
      if (!label) return;
      const now = performance.now();
      if (now - windowStart >= 10000) {
        windowStart = now;
        count = 0;
      }
      if (count >= 5 || (label === previous && now - last < 1000)) return;
      count++;
      last = now;
      previous = label;
      setNote(label);
      clearTimeout(noteTimer);
      noteTimer = setTimeout(() => setNote(""), 5000);
    },
  };
}

export type TerminalActivityState = ReturnType<typeof createTerminalActivity>;
