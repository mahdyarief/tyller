import { RemoteError } from "./api";

/** Both shapes: api.ts `RemoteError` (status+code) and plain wire object `{code,version}` from runtime/internals.ts. */
export function isStaleRevisionError(error: unknown): boolean {
  if (error instanceof RemoteError)
    return error.status === 409 && error.code === "stale_revision";
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    if (e.code === "stale_revision")
      return e.status === undefined || e.status === 409;
  }
  return false;
}
export function isConfirmationRequiredError(error: unknown): boolean {
  if (error instanceof RemoteError)
    return error.status === 409 && error.code === "confirmation_required";
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    if (e.code === "confirmation_required")
      return e.status === undefined || e.status === 409;
  }
  return false;
}
export function isConflictError(error: unknown): boolean {
  if (isConfirmationRequiredError(error)) return false;
  if (error instanceof RemoteError) return error.status === 409;
  if (error && typeof error === "object") {
    const e = error as { code?: unknown; status?: unknown };
    return e.status === 409 || e.code === "stale_revision";
  }
  return false;
}
