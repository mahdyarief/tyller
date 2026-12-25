/**
 * One line describing a transfer: `12.4 / 80 MB · 3.1 MB/s · 20 s left`.
 * Pure, so the wording and the edge cases are tested without a component.
 */

export type TransferSample = {
  done: number;
  total: number;
  startedAt: number;
  now: number;
};

const UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

/** 12.4 MB, 80 MB, 0 B. One decimal, and no trailing `.0`. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const rounded = unit === 0 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded} ${UNITS[unit]}`;
}

/** `20 s`, `1 m 20 s`, `2 h 5 m`. */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return "0 s";
  const whole = Math.round(seconds);
  if (whole < 60) return `${whole} s`;
  const minutes = Math.floor(whole / 60);
  const rest = whole % 60;
  if (minutes < 60) return rest === 0 ? `${minutes} m` : `${minutes} m ${rest} s`;
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  return restMinutes === 0 ? `${hours} h` : `${hours} h ${restMinutes} m`;
}

export function formatTransfer({ done, total, startedAt, now }: TransferSample): string {
  const elapsed = Math.max(0, now - startedAt) / 1000;
  const safeDone = Math.max(0, Math.min(done, total));
  const speed = elapsed > 0 ? safeDone / elapsed : 0;
  const remaining = total - safeDone;
  const progress = `${formatBytes(safeDone)} / ${formatBytes(total)}`;
  if (total <= 0) return `${progress} · done`;
  if (speed <= 0) return `${progress} · estimating…`;
  const left = `${formatDuration(remaining / speed)} left`;
  return `${progress} · ${formatBytes(speed)}/s · ${left}`;
}
