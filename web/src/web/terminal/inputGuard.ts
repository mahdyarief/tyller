// Shared across the old and new panes. Never queue bytes for a different PTY.
export function createInputGuard(
  pending: () => boolean,
  warn: (message: string) => void,
) {
  let interrupted = false;
  return (bytes: Uint8Array, paste = false): boolean => {
    if (!interrupted && !pending()) return true;
    const boundary =
      !paste && bytes.length === 1 && [13, 10, 27].includes(bytes[0]);
    if (!interrupted) {
      warn(
        paste || boundary
          ? "Input not sent while switching tabs. Try again when the terminal is ready."
          : "Input stopped while switching tabs. Press Esc or Enter, then retype the command.",
      );
    }
    // Consume the rest of this command, including Enter. A paste is atomic.
    if (!paste) interrupted = !boundary;
    return false;
  };
}
