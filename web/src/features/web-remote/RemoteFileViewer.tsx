import { LoadingStatus } from "@/ui/loading-status";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { HighlightedNode } from "@/core/codeHighlight";
import type { GitDiffContentResult } from "@/core/commands";

import { errorMessage } from "@/core/errorMessage";
import { pathBasename } from "@/core/pathParent";
import { fsReadFileScoped, gitDiffScoped, type ScopedFile } from "@/web/remoteApi";

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${+(bytes / 1024).toFixed(1)} KB`;
  return `${+(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

type Line = { number: number; nodes: (HighlightedNode & { kind: "text" })[] };

function splitLines(nodes: HighlightedNode[] | null, text: string): Line[] {
  if (!nodes) {
    return text.split("\n").map((line, i) => ({
      number: i + 1,
      nodes: [{ kind: "text", value: line, cls: "" }],
    }));
  }
  const lines: Line[] = [];
  let current: Line = { number: 1, nodes: [] };
  for (const node of nodes) {
    if (node.kind === "break") {
      lines.push(current);
      current = { number: lines.length + 1, nodes: [] };
    } else {
      for (const [i, piece] of node.value.split("\n").entries()) {
        if (i > 0) {
          lines.push(current);
          current = { number: lines.length + 1, nodes: [] };
        }
        if (piece) current.nodes.push({ kind: "text", value: piece, cls: node.cls });
      }
    }
  }
  lines.push(current);
  return lines;
}

function DiffLines(props: { lines: Line[] }) {
  return <div class="font-mono text-[11px] leading-5"><For each={props.lines}>{(line) => <div class="flex"><span class="w-10 shrink-0 select-none pr-2 text-right text-muted-foreground">{line.number}</span><span class="min-w-0 flex-1 whitespace-pre pr-3"><For each={line.nodes}>{(n) => n.cls ? <span class={n.cls}>{n.value}</span> : n.value}</For></span></div>}</For></div>;
}

export function RemoteFileViewer(props: {
  spaceId: string;
  path: string;
  /** "diff" renders a scoped git diff: repoId + staged select the side. */
  mode?: "file" | "diff";
  repoId?: string;
  staged?: boolean;
  onClose: () => void;
}) {
  const diff = () => props.mode === "diff";
  const [file, setFile] = createSignal<ScopedFile | null>(null);
  const [patch, setPatch] = createSignal<GitDiffContentResult | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [nodes, setNodes] = createSignal<HighlightedNode[] | null>(null);

  createEffect(
    () => ({
      spaceId: props.spaceId,
      path: props.path,
      diff: diff(),
      repoId: props.repoId,
      staged: props.staged,
    }),
    (target) => {
      let stale = false;
      setFile(null);
      setPatch(null);
      setError(null);
      setNodes(null);
      if (target.diff) {
        if (!target.repoId) return;
        void gitDiffScoped({
          spaceId: target.spaceId,
          repoId: target.repoId,
          path: target.path,
          staged: !!target.staged,
        })
          .then((result) => {
            if (!stale) setPatch(result);
          })
          .catch((err) => {
            if (!stale) setError(errorMessage(err));
          });
      } else {
        void fsReadFileScoped(target.spaceId, target.path)
          .then((result) => {
            if (!stale) setFile(result);
          })
          .catch((err) => {
            if (!stale) setError(errorMessage(err));
          });
      }
      return () => {
        stale = true;
      };
    },
  );

  createEffect(
    () => {
      const p = patch();
      if (p) return p.isBinary ? undefined : { content: p.fallbackPatch, language: "diff" };
      const f = file();
      return f?.kind === "text" ? { content: f.content, language: f.language } : undefined;
    },
    (source) => {
      setNodes(null);
      if (!source || !source.language || source.content.length > 200_000) return;
      let stale = false;
      void import("@/core/codeHighlight")
        .then(({ highlight }) => highlight(source.content, source.language!))
        .then((result) => {
          if (!stale) setNodes(result);
        })
        .catch(() => {});
      return () => {
        stale = true;
      };
    },
  );

  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      props.onClose();
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("keydown", onKey);
    onCleanup(() => window.removeEventListener("keydown", onKey));
  }

  const lines = createMemo(() => {
    if (diff()) {
      const p = patch();
      return p && !p.isBinary ? splitLines(nodes(), p.fallbackPatch) : [];
    }
    const f = file();
    return f?.kind === "text" ? splitLines(nodes(), f.content) : [];
  });
  const body = createMemo(() => (diff() ? patch() : file()));
  const title = () => (diff() ? `${props.path} (diff)` : `${pathBasename(props.path, true)} (read-only)`);

  return (
    <div
      class="fixed inset-0 z-50 flex items-center justify-center bg-background/60 p-2 sm:p-4"
      onClick={(event) => {
        if (event.target === event.currentTarget) props.onClose();
      }}
    >
      <div
        role="dialog"
        aria-label={title()}
        class="flex h-full max-h-none w-full flex-col overflow-hidden rounded-none border border-border bg-card shadow-lg sm:h-auto sm:max-h-[85vh] sm:max-w-4xl sm:rounded-lg"
      >
        <header class="flex shrink-0 items-center gap-2 border-b border-border px-3 py-2">
          <span class="min-w-0 flex-1 truncate text-sm font-medium">{pathBasename(props.path, true)}</span>
          <span class="shrink-0 rounded border border-border px-1.5 py-0.5 text-[10px] uppercase text-muted-foreground">
            Read-only
          </span>
          <button
            type="button"
            aria-label="Close file viewer"
            onClick={() => props.onClose()}
            class="shrink-0 rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            Close
          </button>
        </header>
        <div class="min-h-0 flex-1 overflow-auto">
          <Show when={error()}>
            {(e) => <p role="alert" class="p-4 text-xs text-destructive">{e()}</p>}
          </Show>
          <Show when={!error() && !body()}>
            <LoadingStatus label="Loading…" shape="document" />
          </Show>
          <Show when={diff()}>
            <Show when={patch()}>
              {(p) => (
                <Show
                  when={!p().isBinary}
                  fallback={<p class="p-4 text-xs">Binary file: open the diff in the app view</p>}
                >
                  <Show when={p().truncated}>
                    <p class="border-b border-border px-4 py-2 text-xs text-muted-foreground">
                      Diff is larger than 2 MB: showing a truncated patch
                    </p>
                  </Show>
                  <DiffLines lines={lines()} />
                </Show>
              )}
            </Show>
          </Show>
          <Show when={!diff()}>
            <Show when={file()}>
              {(f) => (
                <Show
                  when={f().kind === "text"}
                  fallback={
                    <div class="p-4 text-xs">
                      <Show when={f().kind === "binary"}>
                        {(() => {
                          const b = f() as Extract<ScopedFile, { kind: "binary" }>;
                          return (
                            <p>
                              Binary file ({b.mime}, {formatSize(b.size)}): open it in the app view
                            </p>
                          );
                        })()}
                      </Show>
                      <Show when={f().kind === "tooLarge"}>
                        {(() => {
                          const t = f() as Extract<ScopedFile, { kind: "tooLarge" }>;
                          return (
                            <p>
                              File is larger than {formatSize(t.limit)} ({formatSize(t.size)}): open it in the app view
                            </p>
                          );
                        })()}
                      </Show>
                    </div>
                  }
                >
                  <DiffLines lines={lines()} />
                </Show>
              )}
            </Show>
          </Show>
        </div>
      </div>
    </div>
  );
}
