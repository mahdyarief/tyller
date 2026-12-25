/**
 * Uploads one file to a terminal's PTY input. Ported from React.
 * Session-scoped: the session id comes from the caller (or a fresh
 * `/api/app/session` POST), never from persisted storage.
 */
export async function uploadFile(
  ptyId: number,
  file: File,
  sessionId?: string,
  fetchFn: typeof fetch = globalThis.fetch.bind(globalThis),
): Promise<void> {
  const session = sessionId ?? (await (await fetchFn("/api/app/session", {
    method: "POST",
    headers: { "X-Tyller-Remote": "1", "Content-Type": "application/json" },
    body: "{}",
    credentials: "same-origin",
  })).json() as { id: string }).id;
  const body = await file.arrayBuffer();
  const res = await fetchFn(`/api/app/upload?session=${encodeURIComponent(session)}&pty=${ptyId}`, {
    method: "POST",
    headers: { "X-Tyller-Remote": "1", "X-Tyller-Session": session },
    body,
    credentials: "same-origin",
  });
  if (!res.ok) throw new Error(`Upload failed (${res.status})`);
}


import type { WorkspaceEnv } from "@/core/commands";
import type { UploadPlan } from "./uploadPlan";

/** 250 ms … 3 s; six attempts in all. */
export const RETRY_DELAYS_MS = [250, 500, 1000, 1500, 2000, 3000] as const;

/** How many stalled batch 409s (no progress) are retried before giving up. */
const MAX_BATCH_STALLED = RETRY_DELAYS_MS.length;

/** Back-to-back `429`s one request may wait out: minutes, not forever. */
const MAX_THROTTLED = 60;

/** The host's `Retry-After` in ms, 1 s when absent, at most 10 s. */
export function retryAfterMs(response: Response): number {
  const seconds = Number(response.headers.get("Retry-After"));
  if (!Number.isFinite(seconds) || seconds <= 0) return 1000;
  return Math.min(seconds, 10) * 1000;
}

export type UploadProgress = { done: number; total: number };

export type UploadedEntry = { name: string; path: string };

export type UploadOptions = {
  workspace?: WorkspaceEnv;
  onProgress?: (progress: UploadProgress) => void;
  signal?: AbortSignal;
  fetch?: typeof fetch;
  sleep?: (ms: number) => Promise<void>;
  /** The relay session; read from the page's own session when omitted. */
  sessionId?: string;
  /** `"rename"` (keep both) is the default; `"fail"` asks the host to refuse. */
  conflict?: "rename" | "fail";
};

export class UploadAborted extends Error {
  constructor() {
    super("Upload cancelled");
    this.name = "AbortError";
  }
}

function remoteSessionId(): string {
  return (
    (
      globalThis as {
        __TYLLER_REMOTE_SESSION__?: { id?: string };
      }
    ).__TYLLER_REMOTE_SESSION__?.id ?? ""
  );
}

async function waitForRemoteSession(): Promise<void> {
  const ready = (globalThis as { __TYLLER_REMOTE_READY__?: Promise<unknown> })
    .__TYLLER_REMOTE_READY__;
  if (ready) await ready;
}

function abortError(): UploadAborted {
  return new UploadAborted();
}

/**
 * Runs one upload. Resolves with the names the host gave the entries (after
 * any "name copy" rename); rejects with `UploadAborted` on cancel and with an
 * `Error` carrying the host's message otherwise.
 */
export async function runUpload(
  plan: UploadPlan,
  destDir: string,
  options: UploadOptions = {},
): Promise<UploadedEntry[]> {
  const request = options.fetch ?? globalThis.fetch.bind(globalThis);
  const sleep =
    options.sleep ??
    ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  const total = plan.files.reduce((sum, file) => sum + file.size, 0);
  const acknowledged = plan.files.map(() => 0);
  let done = 0;
  const report = () => options.onProgress?.({ done, total });
  const cancelled = () => options.signal?.aborted === true;
  const checkCancel = () => {
    if (cancelled()) throw abortError();
  };

  const baseHeaders = { "X-Tyller-Remote": "1" };

  async function withRetry(
    url: string,
    init: RequestInit,
  ): Promise<Response> {
    let lastError: unknown = new Error("Upload failed");
    let throttled = 0;
    let backoff = false;
    for (let attempt = 0; attempt < RETRY_DELAYS_MS.length; ) {
      checkCancel();
      if (throttled > MAX_THROTTLED) {
        throw new Error("The host stayed busy; try the upload again.");
      }
      if (backoff) await sleep(RETRY_DELAYS_MS[attempt - 1]);
      backoff = false;
      try {
        const response = await request(url, {
          ...init,
          signal: options.signal ?? init.signal,
        });
        if (response.status === 429) {
          throttled += 1;
          await sleep(retryAfterMs(response));
          continue;
        }
        if (response.status !== 503) return response;
        lastError = new Error("The host is busy (503); retrying.");
      } catch (error) {
        if (cancelled()) throw abortError();
        lastError = error;
      }
      attempt += 1;
      backoff = true;
    }
    throw lastError instanceof Error ? lastError : new Error("Upload failed");
  }

  let sessionId = options.sessionId;
  if (!sessionId) {
    await waitForRemoteSession();
    sessionId = remoteSessionId();
  }

  let uploadId: string | null = null;
  try {
    report();
    const begin = await withRetry("/api/app/upload", {
      method: "POST",
      headers: { ...baseHeaders, "Content-Type": "application/json" },
      body: JSON.stringify({
        session: sessionId,
        destDir,
        workspace: options.workspace,
        conflict: options.conflict ?? "rename",
        files: plan.files.map((file) => ({ path: file.path, size: file.size })),
        dirs: plan.dirs,
      }),
    });
    if (!begin.ok) {
      throw new Error(await errorText(begin, "The host refused the upload."));
    }
    const begun = (await begin.json()) as {
      uploadId: string;
      chunkSize: number;
      batchMaxFiles?: number;
    };
    uploadId = begun.uploadId;
    const id = uploadId;
    const chunkSize = Math.max(1, begun.chunkSize);
    const batchMaxFiles =
      typeof begun.batchMaxFiles === "number" ? begun.batchMaxFiles : null;

    const acknowledge = (index: number, received: number) => {
      done += received - acknowledged[index];
      acknowledged[index] = received;
      report();
    };

    const sendFileChunks = async (index: number) => {
      const file = plan.files[index];
      let offset = 0;
      while (offset < file.size) {
        checkCancel();
        const chunk = file.blob.slice(offset, offset + chunkSize);
        const response = await withRetry(
          `/api/app/upload/${encodeURIComponent(id)}?file=${index}&offset=${offset}`,
          {
            method: "PUT",
            headers: {
              ...baseHeaders,
              "Content-Type": "application/octet-stream",
            },
            body: chunk,
          },
        );
        if (response.status === 409) {
          const body = (await response.json().catch(() => null)) as {
            received?: number;
          } | null;
          const received = body?.received;
          if (typeof received !== "number" || received < 0) {
            throw new Error("The host did not say where to resume.");
          }
          acknowledge(index, received);
          offset = received;
          continue;
        }
        if (!response.ok) {
          throw new Error(await errorText(response, "The upload failed."));
        }
        const body = (await response.json()) as { received: number };
        const received = Math.min(body.received, file.size);
        acknowledge(index, received);
        offset = received;
      }
    };

    const sendBatch = async (indices: number[]) => {
      let current = indices.filter((index) => acknowledged[index] === 0);
      let stalled = 0;
      while (current.length > 0) {
        const url = `/api/app/upload/${encodeURIComponent(id)}/batch?files=${current.join(",")}`;
        const body = new Blob(current.map((index) => plan.files[index].blob));
        const response = await withRetry(url, {
          method: "PUT",
          headers: { ...baseHeaders, "Content-Type": "application/octet-stream" },
          body,
        });
        if (response.status === 409) {
          const result = (await response.json().catch(() => null)) as {
            files?: { index: number; received: number }[];
          } | null;
          for (const file of result?.files ?? []) {
            if (typeof file.index === "number" && typeof file.received === "number") {
              acknowledge(file.index, file.received);
            }
          }
          const stillPending = current.filter((index) => acknowledged[index] === 0);
          if (stillPending.length === current.length) {
            stalled += 1;
            if (stalled > MAX_BATCH_STALLED) {
              throw new Error("The host kept refusing the batch without progress.");
            }
            await sleep(RETRY_DELAYS_MS[Math.min(stalled - 1, RETRY_DELAYS_MS.length - 1)]);
          }
          current = stillPending;
          continue;
        }
        if (!response.ok) {
          const text = await response.text().catch(() => "");
          let result: { files?: { index: number; received: number }[] } | null = null;
          if (text.trim().startsWith("{")) {
            try {
              result = JSON.parse(text) as { files?: { index: number; received: number }[] };
            } catch {
              result = null;
            }
          }
          if (result && Array.isArray(result.files)) {
            for (const file of result.files) {
              if (typeof file.index === "number" && typeof file.received === "number") {
                acknowledge(file.index, file.received);
              }
            }
            throw new Error("The batch failed partway (500).");
          }
          throw new Error(text.trim() || `The upload failed. (${response.status})`);
        }
        const result = (await response.json()) as {
          files: { index: number; received: number }[];
        };
        for (const file of result.files) {
          acknowledge(file.index, file.received);
        }
        current = current.filter((index) => acknowledged[index] === 0);
      }
    };

    if (batchMaxFiles === null) {
      for (let index = 0; index < plan.files.length; index += 1) {
        const file = plan.files[index];
        if (file.size === 0) continue;
        await sendFileChunks(index);
      }
    } else {
      const pending: number[] = [];
      let pendingBytes = 0;
      const flushPending = async () => {
        if (pending.length > 0) {
          await sendBatch(pending);
          pending.length = 0;
          pendingBytes = 0;
        }
      };
      for (let index = 0; index < plan.files.length; index += 1) {
        const file = plan.files[index];
        if (file.size === 0) continue;
        if (file.size > chunkSize) {
          await flushPending();
          await sendFileChunks(index);
          continue;
        }
        if (pending.length >= batchMaxFiles || pendingBytes + file.size > chunkSize) {
          await flushPending();
        }
        pending.push(index);
        pendingBytes += file.size;
      }
      await flushPending();
    }

    const finish = await withRetry(
      `/api/app/upload/${encodeURIComponent(uploadId)}/finish`,
      { method: "POST", headers: baseHeaders },
    );
    if (!finish.ok) {
      throw new Error(await errorText(finish, "The host refused the upload."));
    }
    const finished = (await finish.json()) as { entries?: UploadedEntry[] };
    return finished.entries ?? [];
  } catch (error) {
    if (error instanceof UploadAborted || cancelled()) {
      if (uploadId) {
        await request(`/api/app/upload/${encodeURIComponent(uploadId)}`, {
          method: "DELETE",
          headers: baseHeaders,
        }).catch(() => undefined);
      }
      throw abortError();
    }
    throw error;
  }
}

async function errorText(response: Response, fallback: string): Promise<string> {
  const text = await response.text().catch(() => "");
  return text.trim() || `${fallback} (${response.status})`;
}
