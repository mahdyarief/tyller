import { commands, type FrontendResponse_Deserialize } from "@/core/commands";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { createEffect } from "solid-js";
import { createReadinessQueue } from "./lib/readiness";
import {
  AskpassParamsError,
  askAskpass,
  parseAskpassQuestion,
} from "@/features/ssh/askpass";
import { toast } from "@/ui/toast";

type ControlContext = {
  /** The desktop window, or the `/app` page, that shows the caller. */
  window_id: string;
  space_id: string;
  tab_id: number | null;
  pane_id: number | null;
  source: "caller" | "active";
};

type ControlRequest = {
  id: string;
  method: string;
  params: unknown;
  context: ControlContext;
};

type Options = {
  secondary?: boolean;
  /** Set in an `/app` page: the requests the host routed to it. */
  requests?: () => unknown;
  toolView?: () => import("./workspaceTools").ToolView | undefined;
  ready(): boolean;
  navigate(tabId: number, line: number, focus: boolean, column?: number): void;
  editor?(spaceId: string, path: string): number | undefined;
  beside?(spaceId: string, origin: number | null, tabId: number): boolean;
};

class RequestError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

function parseOpenRequest(params: unknown) {
  if (typeof params !== "object" || params === null) {
    throw new RequestError("invalid_params", "open parameters are required");
  }
  const {
    path,
    line,
    column,
    focus = true,
  } = params as Record<string, unknown>;
  if (typeof path !== "string" || path.length === 0) {
    throw new RequestError("invalid_params", "open path is required");
  }
  if (
    line !== undefined &&
    (typeof line !== "number" || !Number.isSafeInteger(line) || line < 1)
  ) {
    throw new RequestError("invalid_params", "line must be a positive integer");
  }
  if (column !== undefined) {
    throw new RequestError(
      "unsupported_parameter",
      "column targeting is not supported yet",
    );
  }
  if (typeof focus !== "boolean") {
    throw new RequestError("invalid_params", "focus must be a boolean");
  }
  return { path, line, focus };
}

/** OpenSSH's question: shown in the askpass dialog, answered to the CLI. */
async function answerAskpass(
  request: ControlRequest,
): Promise<FrontendResponse_Deserialize> {
  let question: ReturnType<typeof parseAskpassQuestion>;
  try {
    question = parseAskpassQuestion(request.id, request.params);
  } catch (error) {
    if (error instanceof AskpassParamsError)
      throw new RequestError("invalid_params", error.message);
    throw error;
  }
  if (question.kind === "notice") {
    // Information only (touch a security key): ssh ends it by itself.
    toast(`SSH: ${question.host}`, { description: question.prompt.trim() });
    return { ok: true, result: { answer: "", confirmed: false } };
  }
  const answer = await askAskpass(question);
  return answer
    ? { ok: true, result: answer }
    : { ok: false, error: { code: "cancelled", message: "dismissed" } };
}

const setFrontendReady = createReadinessQueue((ready) =>
  commands.controlFrontendReady(ready),
);

async function handleRequest(
  request: ControlRequest,
  options: Options,
): Promise<FrontendResponse_Deserialize> {
  const { method, params, context } = request;
  if (method === "askpass") return answerAskpass(request);
  if (method === "identify") return { ok: true, result: context };
  if (
    ["get_selection", "notify", "list_terminals", "manage_layout"].includes(
      method,
    )
  ) {
    if (!options.toolView || context.source !== "caller")
      throw new RequestError("no_context", "Missing caller");
    const { workspaceTool } = await import("./workspaceTools");
    return workspaceTool(
      options.toolView,
      context.space_id,
      context.tab_id,
      method,
      params as Parameters<typeof workspaceTool>[4],
    );
  }
  if (method === "show_diff") {
    if (context.source !== "caller")
      throw new RequestError("no_context", "Missing caller");
    const { target, focus } = params as {
      target: {
        path: string;
        originalPath: string | null;
        repoRoot: string;
        mode: "+" | "-";
      };
      focus: boolean;
    };
    const tabId = await commands.workspaceCommand({
      kind: "openTab",
      spaceId: context.space_id,
      activate: focus,
      tab: { ...target, kind: "gitDiff", pin: false },
    });
    if (tabId == null)
      throw new RequestError("open_failed", "Could not open Git diff");
    return { ok: true, result: { tabId } };
  }
  if (["get_diagnostics", "show_preview", "open_file"].includes(method)) {
    // Only normalized host requests reach this bridge.
    const args = params as {
      path: string;
      focus: boolean;
      line?: number;
      column?: number;
      mode?: string;
      beside?: boolean;
      revision?: number;
      offset?: number;
    };
    const { path, focus, line, column } = args;
    const spaceId = context.space_id;
    if (context.source !== "caller" || !path)
      throw new RequestError("no_context", "Missing caller");
    if (method === "get_diagnostics") {
      const { readDiagnostics } = await import(
        "@/features/editor/lib/diagnosticsStore"
      );
      const tabId = options.editor?.(spaceId, path);
      const result =
        tabId == null
          ? { status: "not_analyzed", items: [] }
          : readDiagnostics(
              { spaceId, host: "local", tabId },
              path,
              args.offset,
              args.revision,
            );
      return { ok: true, result };
    }
    const preview = method === "show_preview";
    const split = args.mode === "split";
    const markdown = /\.(md|markdown)$/i.test(path);
    if (
      preview &&
      !markdown &&
      !/\.(mmd|mermaid)$/i.test(path) &&
      (split || !/\.(html?|pdf)$/i.test(path))
    )
      throw new RequestError("unsupported", "Unsupported preview mode");
    const tabId = await commands.workspaceCommand({
      kind: "openTab",
      spaceId,
      activate: focus,
      tab:
        preview && markdown && !split
          ? { kind: "markdown", path }
          : { kind: "editor", path, pin: true },
    });
    if (tabId == null)
      throw new RequestError("open_failed", "Could not open file");
    if (preview) {
      const { present } = await import("./preview");
      present({ path, tabId, split });
    }
    if (line !== undefined || column !== undefined)
      options.navigate(tabId, line ?? 1, focus, column);
    const beside =
      preview &&
      args.beside &&
      !focus &&
      options.beside?.(spaceId, context.tab_id, tabId);
    return {
      ok: true,
      result: {
        tabId,
        spaceId,
        path,
        placement: beside ? "beside" : "tab",
        focusRequested: focus,
      },
    };
  }
  if (method !== "open") {
    throw new RequestError(
      "unknown_method",
      `unsupported frontend method '${method}'`,
    );
  }

  const { path, line, focus } = parseOpenRequest(params);
  let focused = false;
  if (focus && !options.requests) {
    const window = getCurrentWindow();
    try {
      await window.show();
      await window.setFocus();
      focused = true;
    } catch (error) {
      console.warn("[tyller] could not focus control target:", error);
    }
  }
  const tabId = await commands.workspaceCommand({
    kind: "openTab",
    spaceId: context.space_id,
    activate: focus,
    tab: { kind: "editor", path, pin: true },
  });
  if (tabId === null)
    throw new RequestError(
      "open_failed",
      "Tyller could not create an editor tab",
    );
  if (line !== undefined) options.navigate(tabId, line, focus);
  return {
    ok: true,
    result: {
      path,
      line: line ?? null,
      tab_id: tabId,
      space_id: context.space_id,
      focus_requested: focus,
      focused,
    },
  };
}

async function answerRequest(
  request: ControlRequest,
  options: Options,
): Promise<FrontendResponse_Deserialize> {
  try {
    return await handleRequest(request, options);
  } catch (error) {
    return {
      ok: false,
      error:
        error instanceof RequestError
          ? { code: error.code, message: error.message }
          : {
              code: "frontend_error",
              message: String((error as Error | null)?.message ?? error),
            },
    };
  }
}

/** The host allows each request once and only while this page may act on it. */
async function takePageRequest(request: ControlRequest, options: Options) {
  const turn = (response?: FrontendResponse_Deserialize) =>
    invoke<boolean>("control_page_turn", { requestId: request.id, response });
  try {
    if (!(await turn())) return;
    if (!(await turn(await answerRequest(request, options))))
      console.warn(`[tyller] control response expired: ${request.id}`);
  } catch (error) {
    console.error("[tyller] control request failed:", error);
  }
}

export function installControlBridge(options: Options): void {
  const { requests } = options;
  if (requests) {
    createEffect(
      // Copied, so that a later topic update cannot change a running request.
      () => JSON.stringify((options.ready() && requests()) || []),
      (list) => {
        for (const request of JSON.parse(list) as ControlRequest[])
          void takePageRequest(request, options);
      },
    );
    return;
  }
  createEffect(options.ready, (ready) => {
    if (!ready) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    async function respond(request: ControlRequest) {
      const response = await answerRequest(request, options);
      try {
        if (!(await commands.controlRespond(request.id, response))) {
          console.warn(`[tyller] control response expired: ${request.id}`);
        }
      } catch (error) {
        console.error("[tyller] control response failed:", error);
      }
    }

    void listen<ControlRequest>("tyller:control-request", (event) => {
      if (!disposed) void respond(event.payload);
    })
      .then((stop) => {
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;
        if (!options.secondary) return setFrontendReady(true);
      })
      .catch((error) =>
        console.error("[tyller] control bridge setup failed:", error),
      );

    return () => {
      disposed = true;
      unlisten?.();
      if (!options.secondary)
        void setFrontendReady(false).catch((error) => {
          console.error("[tyller] control bridge cleanup failed:", error);
        });
    };
  });
}
