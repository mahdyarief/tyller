// Keep only line numbers for recently hidden panes, never terminal contents.
type Position = { offset: number; history: number };
const positions = new Map<string, Position & { sequence: number }>();

export function rememberScroll(
  key: string,
  position: Position,
  sequence: number,
) {
  positions.delete(key);
  if (position.offset <= 0) return;
  positions.set(key, { ...position, sequence });
  if (positions.size > 64) {
    const oldest = positions.keys().next().value;
    if (oldest !== undefined) positions.delete(oldest);
  }
}

export function resumeScroll(
  key: string,
  history: number,
  sequence: number,
  truncated: boolean,
) {
  const previous = positions.get(key);
  positions.delete(key);
  if (!previous || sequence < previous.sequence) return 0;
  // New output increases distance from the bottom. A truncated replay no
  // longer has the same origin, so retain the nearest available offset.
  return truncated || history < previous.history
    ? Math.min(history, previous.offset)
    : previous.offset + history - previous.history;
}
