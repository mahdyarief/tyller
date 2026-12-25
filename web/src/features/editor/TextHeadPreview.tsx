import { commands, type WorkspaceEnv } from "@/core/commands";
import { createEffect, createSignal, Show } from "solid-js";

export const TEXT_HEAD_BYTES = 256 * 1024;

export function formatHeadSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function headSummary(
  shownBytes: number,
  sizeLabel: string,
  truncated: boolean,
): string {
  return truncated
    ? `Showing the first ${formatHeadSize(shownBytes)} of ${sizeLabel} · read-only`
    : `${sizeLabel} · read-only`;
}

type State =
  | { path: string; status: "loading" }
  | {
      path: string;
      status: "ready";
      content: string;
      size: number;
      truncated: boolean;
      nextOffset: number | null;
    }
  | { path: string; status: "error"; message: string };

type Props = {
  path: string;
  sizeLabel: string;
  workspace?: WorkspaceEnv | null;
  onOpenAnyway?: () => void;
};

export function TextHeadPreview(props: Props) {
  const [state, setState] = createSignal<State>({ path: props.path, status: "loading" });
  let scrollRef: HTMLPreElement | undefined;
  let loadingRef = false;
  let offsetRef = 0;

  const readChunk = (path: string, offset: number, maxBytes: number) =>
    commands.fsReadHead(path, props.workspace ?? null, maxBytes, true, offset);

  createEffect(() => props.path, (path) => {
    let cancelled = false;
    setState({ path, status: "loading" });
    offsetRef = 0;
    loadingRef = false;

    readChunk(path, 0, TEXT_HEAD_BYTES)
      .then((head) => {
        if (cancelled) return;
        offsetRef = head.nextOffset ?? head.size;
        setState({
          path,
          status: "ready",
          content: head.content,
          size: head.size,
          truncated: head.truncated,
          nextOffset: head.nextOffset,
        });
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setState({
          path,
          status: "error",
          message: error instanceof Error ? error.message : String(error),
        });
      });

    return () => {
      cancelled = true;
    };
  });

  const loadMore = async () => {
    if (loadingRef) return;
    const el = scrollRef;
    const start = offsetRef;
    loadingRef = true;
    try {
      const head = await readChunk(props.path, start, TEXT_HEAD_BYTES);
      offsetRef = head.nextOffset ?? start + TEXT_HEAD_BYTES;
      setState((prev) => {
        if (prev.status !== "ready" || prev.path !== props.path) return prev;
        return {
          ...prev,
          content: prev.content + head.content,
          truncated: head.truncated,
          nextOffset: head.nextOffset,
        };
      });
    } catch {
      // A failed page leaves the visible text alone; scrolling back in tries
      // the same offset again.
    } finally {
      loadingRef = false;
      requestAnimationFrame(() => {
        if (el) el.scrollTop = el.scrollHeight;
      });
    }
  };

  const onScroll = () => {
    const el = scrollRef;
    const s = state();
    if (!el || s.status !== "ready" || !s.truncated) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight > 64) return;
    if (s.nextOffset === null) return;
    void loadMore();
  };

  const s = () => state();
  const actions = (
    <div class="flex shrink-0 items-center gap-1.5">
      <Show when={props.onOpenAnyway}>
        {(open) => (
          <button
            type="button"
            onClick={() => open()()}
            title="Loads the whole file; syntax features stay off"
            class="rounded-md border border-border bg-background px-2 py-0.5 text-foreground hover:bg-accent"
          >
            Open anyway
          </button>
        )}
      </Show>
    </div>
  );

  return (
    <Show
      when={s().path === props.path && s().status !== "loading"}
      fallback={
        <div class="flex h-full items-center justify-center text-xs text-muted-foreground">
          Loading the start of the file…
        </div>
      }
    >
      <Show
        when={s().status !== "error"}
        fallback={
          <div class="flex h-full flex-col items-center justify-center gap-2 px-6 text-center text-xs">
            <div class="text-sm text-foreground">File too large</div>
            <div class="text-muted-foreground">
              {props.sizeLabel} · no preview{" "}
              {(s() as Extract<State, { status: "error" }>).message}
            </div>
            {actions}
          </div>
        }
      >
        {(() => {
          const ready = s() as Extract<State, { status: "ready" }>;
          return (
            <div class="flex h-full min-h-0 flex-col bg-background">
              <div class="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-muted/60 px-3 py-1.5 text-xs text-muted-foreground">
                <span>
                  {headSummary(
                    new TextEncoder().encode(ready.content).length,
                    props.sizeLabel,
                    ready.truncated,
                  )}
                </span>
                {actions}
              </div>
              <pre
                ref={(el) => (scrollRef = el)}
                onScroll={onScroll}
                class="select-text min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-all px-4 py-3 font-mono text-[12px] leading-5 text-foreground"
              >
                {ready.content}
                <Show when={ready.truncated}>
                  <span class="select-none text-muted-foreground">
                    {"\n"}… the rest of the file is not shown
                  </span>
                </Show>
              </pre>
            </div>
          );
        })()}
      </Show>
    </Show>
  );
}
