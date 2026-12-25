import { commands, type WorkspaceEnv } from "@/core/commands";
import { openExternalUrl } from "@/core/external-link";
import { liveServerUrl, useLiveServerStore } from "@/features/live-server/liveServer";
import { openUrlInPreview } from "@/features/preview/lib/navigator";
import { toast } from "@/ui/toast";
import { checkReadable } from "@/core/pathReadPolicy";
import { previewBoundary } from "@/features/markdown/lib/assetPath";
import { isPreviewTrusted, trustPreview } from "@/features/editor/lib/htmlPreviewTrust";
import {
  createHtmlPreviewPublisher,
  hasActiveContent,
  type PreviewScroll,
  readScrollMessage,
  withScrollBridge,
} from "@/features/editor/lib/htmlPreview";
import {
  hasRemoteScripts,
  maybeInlineHtmlAssets,
} from "@/features/editor/lib/inlineHtmlAssets";
import { convertFileSrc } from "@tauri-apps/api/core";
import {
  createEffect,
  createSignal,
  onCleanup,
  Show,
} from "solid-js";

type Props = {
  html: string;
  path?: string | null;
  workspaceRoot?: string | null;
  workspace?: WorkspaceEnv | null;
};

type BlockedScripts = "local" | "remote" | null;

async function readTextForPreview(path: string, workspace: WorkspaceEnv | null) {
  const result = await commands.fsReadFile(path, workspace, null);
  if (result.kind === "text") return result.content;
  throw new Error(result.kind === "binary" ? "binary file" : "file too large");
}

async function readBinaryForPreview(path: string, workspace: WorkspaceEnv | null) {
  const result = await commands.fsReadBinary(path, workspace);
  if (result.kind === "binary") return result.content;
  throw new Error("file too large");
}

export function HtmlPreview(props: Props) {
  const [src, setSrc] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [scriptsBlocked, setScriptsBlocked] = createSignal<BlockedScripts>(null);
  let publisher: ReturnType<typeof createHtmlPreviewPublisher> | null = null;
  let frame: HTMLIFrameElement | null = null;
  const scroll: PreviewScroll = { x: 0, y: 0 };
  const blockedByToken = new Map<string, BlockedScripts>();
  let pathRef = props.path ?? null;
  let workspaceRootRef = props.workspaceRoot ?? null;
  let workspaceRef = props.workspace ?? null;

  createEffect(() => undefined, () => {
    pathRef = props.path ?? null;
    workspaceRootRef = props.workspaceRoot ?? null;
    workspaceRef = props.workspace ?? null;
  });

  createEffect(() => undefined, () => {
    const blocked = blockedByToken;
    const instance = createHtmlPreviewPublisher({
      publish: async (source) => {
        const docPath = pathRef;
        const boundary = docPath
          ? previewBoundary(docPath, workspaceRootRef ?? null)
          : null;
        const inlined = await maybeInlineHtmlAssets(
          source,
          docPath,
          {
            readText: (p) => readTextForPreview(p, workspaceRef),
            readBinary: (p) => readBinaryForPreview(p, workspaceRef),
          },
          boundary
            ? { boundary, isReadable: (abs) => checkReadable(abs).ok }
            : undefined,
        );
        const usedLocalFiles = inlined !== source;
        const trusted = boundary !== null && isPreviewTrusted(boundary);
        const scripts = !usedLocalFiles || trusted;
        const token = await commands.fsPublishHtml(
          scripts ? withScrollBridge(inlined, scroll) : inlined,
          scripts,
          trusted,
        );
        blocked.set(
          token,
          !scripts && hasActiveContent(inlined)
            ? "local"
            : !trusted && boundary !== null && hasRemoteScripts(inlined)
              ? "remote"
              : null,
        );
        return token;
      },
      drop: async (token) => {
        blocked.delete(token);
        try {
          await commands.fsDropHtml(token);
        } catch {
          // A consumed or evicted token is already gone.
        }
      },
      onReady: (token) => {
        setScriptsBlocked(blocked.get(token) ?? null);
        setSrc(convertFileSrc(token, "tyller-doc"));
        setError(null);
      },
      onError: (message) => setError(message),
    });
    publisher = instance;
    onCleanup(() => {
      instance.dispose();
      publisher = null;
      blocked.clear();
    });
  });

  // The frame reports its scroll position so the next render can restore it.
  createEffect(() => undefined, () => {
    const onMessage = (event: MessageEvent) => {
      if (event.source !== frame?.contentWindow) return;
      const next = readScrollMessage(event.data);
      if (next) {
        scroll.x = next.x;
        scroll.y = next.y;
      }
    };
    window.addEventListener("message", onMessage);
    onCleanup(() => window.removeEventListener("message", onMessage));
  });

  // A different document starts at the top.
  createEffect(() => props.path, () => {
    scroll.x = 0;
    scroll.y = 0;
  });

  // Republish when content changes.
  createEffect(() => [props.html, props.path, props.workspaceRoot] as const, () => {
    publisher?.request(props.html);
  });

  const allowScripts = () => {
    if (!props.path) return;
    trustPreview(previewBoundary(props.path, props.workspaceRoot ?? null));
    publisher?.request(props.html);
  };

  const serveLive = () => {
    if (!props.path) return;
    const path = props.path;
    void useLiveServerStore
      .getState()
      .start(path, { workspace: workspaceRef ?? undefined })
      .then((server) => {
        const url = liveServerUrl(server, path);
        if (!openUrlInPreview(url)) void openExternalUrl(url);
      })
      .catch((error: unknown) => {
        toast.error("Live Server", { description: String(error) });
      });
  };

  return (
    <Show
      when={!error()}
      fallback={
        <div class="flex h-full flex-col items-center justify-center gap-1 px-6 text-center">
          <div class="text-sm text-destructive">Preview unavailable</div>
          <div class="text-xs text-muted-foreground">{error()}</div>
        </div>
      }
    >
      <Show
        when={src()}
        fallback={
          <div class="flex h-full items-center justify-center text-xs text-muted-foreground">
            Rendering preview...
          </div>
        }
      >
        {(s) => (
          <div class="flex h-full min-h-0 flex-col">
            <Show when={scriptsBlocked()}>
              <div class="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-muted/60 py-1.5 pl-3 pr-44 text-xs text-muted-foreground">
                <span>
                  {scriptsBlocked() === "local"
                    ? "Scripts are off: this page loads local files, and its scripts could read them and send them out."
                    : "Scripts from the web are off: this page loads libraries from a CDN."}
                </span>
                <span class="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    onClick={allowScripts}
                    class="shrink-0 rounded-md border border-border bg-background px-2 py-0.5 text-foreground hover:bg-accent"
                  >
                    Run scripts for this folder
                  </button>
                  <Show when={props.path}>
                    <button
                      type="button"
                      onClick={serveLive}
                      title="Serve the folder at http://localhost and open the page in a preview tab"
                      class="shrink-0 rounded-md border border-border bg-background px-2 py-0.5 text-foreground hover:bg-accent"
                    >
                      Open with Live Server
                    </button>
                  </Show>
                </span>
              </div>
            </Show>
            <iframe
              ref={(el) => (frame = el)}
              src={s()}
              title="HTML preview"
              sandbox="allow-scripts"
              referrerpolicy="no-referrer"
              class="min-h-0 w-full flex-1 border-none bg-white"
            />
          </div>
        )}
      </Show>
    </Show>
  );
}
