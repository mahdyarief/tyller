export function isRemoteRuntime(): boolean {
  return Boolean(
    (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__,
  );
}
