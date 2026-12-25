import type { WorkspaceEnv } from "@/core/commands";
import { createAssetGrant } from "@/core/assetGrant";
import { previewBoundary } from "@/features/markdown/lib/assetPath";
import { splitFrontmatter } from "@/features/markdown/lib/frontmatter";
import { findMarkdownFragment } from "@/features/markdown/lib/headingAnchors";
import {
  readOutlineHidden,
  writeOutlineHidden,
} from "@/features/markdown/lib/outlinePref";
import { buildAnchors, lineForOffset, offsetForLine } from "@/features/markdown/lib/sourceMap";
import {
  collectHeadingLines,
  type HeadingAnchorInfo,
} from "@/features/markdown/lib/splitDocument";
import { createEffect, createMemo, createRenderEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { parseMarkdownForPreview } from "./markdownContent";
import { parseMarkdown } from "./markdownContent";
import { OnThisPage, OUTLINE_MIN_WIDTH } from "./OnThisPage";
import { renderMarkdown } from "./renderMarkdown";
import type { TocHeading } from "./useMarkdownHeadings";

/**
 * Renders a markdown source string (usually the live editor buffer, dirty or
 * not) so raw/split/rendered can share one document. Used standalone in
 * `rendered` mode by the disk-backed pane too, via the optional override.
 */
export type LiveMarkdownPreviewProps = {
  path: string;
  workspace?: WorkspaceEnv | null;
  workspaceRoot?: string | null;
  visible: boolean;
  /** Live buffer override; when set, disk is not consulted. */
  source?: string | null;
  /** Editor line to mirror into the preview (split sync), 1-based. */
  syncLine?: number | null;
  onSyncLineConsumed?: () => void;
  onOpenFile?: (path: string, pin?: boolean, fragment?: string) => void;
  scrollToFragment?: string | null;
  onFragmentConsumed?: () => void;
  onRunCommand?: (command: string) => boolean;
  /** Reports heading lines + frontmatter so the host can build an outline. */
  onMeta?: (meta: {
    headings: HeadingAnchorInfo[];
    fields: Array<[string, string]> | null;
    scrollToLine: (line: number) => void;
  }) => void;
};

export function LiveMarkdownPreview(props: LiveMarkdownPreviewProps) {
  const workspace = () => props.workspace ?? null;
  const source = createMemo(() => props.source ?? null);
  const split = createMemo(() => (source() === null ? null : splitFrontmatter(source()!)));
  const tree = createMemo(() => {
    const body = split()?.body;
    if (body === undefined || body === null) return null;
    try {
      return parseMarkdownForPreview(body);
    } catch {
      return parseMarkdown(body);
    }
  });
  const headings = createMemo(() => {
    const t = tree();
    const s = source();
    if (!t || s === null) return [] as HeadingAnchorInfo[];
    return collectHeadingLines(t, s, split()?.lineOffset ?? 0);
  });
  const boundary = createMemo(() =>
    previewBoundary(props.path, props.workspaceRoot ?? null),
  );
  const grant = createAssetGrant(
    () => (source() === null ? null : boundary()),
    workspace,
  );

  const [outlineHidden, setOutlineHidden] = createSignal(readOutlineHidden());
  const hideOutline = (hidden: boolean) => {
    setOutlineHidden(hidden);
    writeOutlineHidden(hidden);
  };
  const [wide, setWide] = createSignal(true);
  const showOutlinePanel = () => wide() && !outlineHidden() && headings().length > 0;
  const outline = createMemo<TocHeading[]>(() =>
    headings().map((h, i) => ({
      id: String(i),
      level: h.level,
      text: h.text || `Heading ${h.level}`,
      line: h.line ?? 0,
    })),
  );
  const [root, setRoot] = createSignal<HTMLDivElement>();
  createRenderEffect(root, (el) => {
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      setWide(entry.contentRect.width >= OUTLINE_MIN_WIDTH);
    });
    observer.observe(el);
    onCleanup(() => observer.disconnect());
  });
  let scroll!: HTMLDivElement;
  let body!: HTMLDivElement;
  let scrollTop = 0;
  // Guard for split sync: applying a programmatic scroll must not echo back.
  let applyingSync = false;
  let localImages: ReturnType<typeof renderMarkdown>["localImages"] = [];

  const renderInput = createMemo(() => ({
    tree: tree(),
    path: props.path,
    boundary: boundary(),
  }));

  createEffect(
    () => props.path,
    () => {
      scrollTop = 0;
      if (scroll) scroll.scrollTop = 0;
    },
  );

  createEffect(renderInput, (input) => {
    if (!input.tree) {
      body?.replaceChildren();
      localImages = [];
      return;
    }
    const controller = new AbortController();
    const rendered = renderMarkdown(input.tree, {
      path: input.path,
      boundary: input.boundary,
      openFile: (...args) => props.onOpenFile?.(...args),
      runCommand: (command) => props.onRunCommand?.(command) ?? false,
      signal: controller.signal,
    });
    body.replaceChildren(rendered.fragment);
    localImages = rendered.localImages;
    if (scroll.scrollTop !== scrollTop) scroll.scrollTop = scrollTop;
    return () => controller.abort();
  });

  createEffect(
    () => ({ input: renderInput(), url: grant.urlFor(boundary()) }),
    ({ url }) => {
      for (const { image, path } of localImages) {
        const src = url ? grant.urlFor(path) : null;
        if (src && image.getAttribute("src") !== src) image.src = src;
        if (!src && image.hasAttribute("src")) image.removeAttribute("src");
      }
    },
  );

  // Build heading anchors for scroll sync once the DOM settles.
  const currentAnchors = () => {
    if (!body || !scroll) return [];
    const lines = (source() ?? "").split("\n").length;
    const anchors = headings()
      .filter((h) => h.line !== null && body.querySelector(`[data-markdown-heading]`) !== null)
      .map((h, i) => {
        const els = body.querySelectorAll("[data-markdown-heading]");
        const el = els[i];
        const offset = el
          ? el.getBoundingClientRect().top - scroll.getBoundingClientRect().top + scroll.scrollTop
          : 0;
        return { line: h.line!, offset };
      });
    return buildAnchors(anchors, lines, scroll.scrollHeight);
  };

  createEffect(
    () => props.syncLine,
    (line) => {
      if (line === null || line === undefined || !scroll) return;
      const anchors = currentAnchors();
      if (anchors.length <= 2) return;
      applyingSync = true;
      try {
        scroll.scrollTop = offsetForLine(anchors, line);
      } finally {
        applyingSync = false;
      }
      props.onSyncLineConsumed?.();
    },
  );

  createEffect(
    () => ({
      visible: props.visible,
      fragment: props.scrollToFragment,
      input: renderInput(),
    }),
    ({ visible, fragment, input }) => {
      if (!visible || !fragment || !input.tree) return;
      findMarkdownFragment(body, fragment)?.scrollIntoView({ block: "start" });
      props.onFragmentConsumed?.();
    },
  );

  createEffect(headings, (list) => {
    props.onMeta?.({
      headings: list,
      fields: split()?.frontmatter?.fields ?? null,
      scrollToLine: (line) => {
        const anchors = currentAnchors();
        if (anchors.length > 2) scroll.scrollTop = offsetForLine(anchors, line);
      },
    });
  });

  return (
    <div ref={setRoot} class="relative flex h-full w-full overflow-hidden bg-background">
      {/* The same column as the rendered view; a pane too narrow for it shows no outline. */}
      <Show when={showOutlinePanel()}>
        <aside
          role="navigation"
          aria-label="Document outline"
          class="relative order-2 w-[12.5rem] shrink-0 overflow-hidden border-s border-border bg-popover/30 px-2.5 pb-3 pt-11"
        >
          <OnThisPage
            headings={outline()}
            onNavigate={(h) => {
              const line = headings()[Number(h.id)]?.line ?? null;
              if (line === null) return;
              const anchors = currentAnchors();
              if (anchors.length > 2) scroll.scrollTop = offsetForLine(anchors, line);
            }}
            onHide={() => hideOutline(true)}
          />
        </aside>
      </Show>
      <Show when={wide() && outlineHidden() && headings().length > 0}>
        <button
          type="button"
          onClick={() => hideOutline(false)}
          class="absolute left-3 top-3 z-10 rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground"
          title="Show outline"
        >
          Outline
        </button>
      </Show>
      <div class="order-1 flex min-w-0 flex-1 flex-col">
      <Show when={split()?.frontmatter?.fields}>
        {(fields) => (
          <dl class="grid shrink-0 grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 border-b border-border/60 px-3 py-2 text-[11px]">
            <For each={fields()}>
              {([key, value]) => (
                <>
                  <dt class="font-medium text-muted-foreground">{key}</dt>
                  <dd class="truncate">{value}</dd>
                </>
              )}
            </For>
          </dl>
        )}
      </Show>
      <div
        ref={scroll}
        onScroll={() => {
          scrollTop = scroll.scrollTop;
          if (applyingSync) return;
          // Echo the preview's own scroll only through the host prop; the
          // host decides whether to mirror it back into the editor.
          props.onSyncLineConsumed?.();
          void lineForOffset;
        }}
        class="flex-1 overflow-auto"
      >
        <div class={showOutlinePanel() ? "px-8 py-6" : "px-8 pb-6 pt-11"}>
          <Show when={grant.error()}>
            {(error) => (
              <div class="mb-3 text-xs text-muted-foreground">
                <p role="alert">Local images unavailable: {error()}</p>
                <button type="button" class="underline" onClick={grant.retry}>
                  Retry images
                </button>
              </div>
            )}
          </Show>
          <div
            ref={body}
            class="markdown-body select-text"
          />
        </div>
      </div>
      </div>
    </div>
  );
}
