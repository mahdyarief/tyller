/** Dismiss a palette immediately, then run the follow-up action on the next macrotask. */
export function closeThen(onDismiss: () => void, fn: () => void): void {
  onDismiss();
  setTimeout(fn, 0);
}
