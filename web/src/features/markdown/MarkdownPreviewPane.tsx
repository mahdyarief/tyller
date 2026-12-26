import { createAssetGrant } from "@/core/assetGrant";
import type { WorkspaceEnv } from "@/core/commands";
import { previewBoundary } from "@/features/markdown/lib/assetPath";
import { splitFrontmatter } from "@/features/markdown/lib/frontmatter";
import { findMarkdownFragment } from "@/features/markdown/lib/headingAnchors";
import { stampHeadingIds } from "@/features/markdown/lib/stampHeadingIds";
import { buildAnchors, lineForOffset } from "@/features/markdown/lib/sourceMap";
import { markdownMindMap, rememberMarkdownView } from "@/features/markdown/lib/markmapView";
import type { MarkdownViewMode as MarkdownView } from "@/ui/markdown-view-toggle";
import { createEffect, lazy, untrack, createMemo, createSignal, onCleanup, createRenderEffect, Show } from "solid-js";
import { MARKDOWN_FIND_EVENT } from "./lib/findEvent";
import { MarkdownFindBar } from "./MarkdownFindBar";
import { parseMarkdown, parseMarkdownForPreview } from "./markdownContent";
import {
  createMarkdownDocument,
  type MarkdownStatus,
} from "./markdownDocument";
import { OnThisPage, OUTLINE_MIN_WIDTH } from "./OnThisPage";
import { renderMarkdown } from "./renderMarkdown";
import { parseHeadings, type TocHeading } from "./useMarkdownHeadings";

/** The preview the reader last touched; it answers the find shortcut. */
let lastTouched: HTMLElement | null = null;

export type MarkdownPreviewProps = {
  tabId?: number;
  path: string;
  workspace?: WorkspaceEnv | null;
  workspaceRoot?: string | null;
  visible: boolean;
  onSetView?: (mode: MarkdownView, line?: number) => void;
  onOpenFile?: (path: string, pin?: boolean, fragment?: string) => void;
  scrollToFragment?: string | null;
  onFragmentConsumed?: () => void;
  onRunCommand?: (command: string) => boolean;
  /** Live buffer override (split/rendered from the editor). When set, the
   * disk document is bypassed so dirty edits render immediately. */
  source?: string | null;
  /** Keep the top-right corner clear for controls drawn over the pane. */
  reserveCorner?: boolean;
};

function documentMessage(status: MarkdownStatus) {
  switch (status.kind) {
    case "loading":
      return "Loading…";
    case "error":
      return `Failed to read file: ${status.message}`;
    case "binary":
      return "Binary file — cannot render as markdown.";
    case "toolarge":
      return `File is ${status.size} bytes; limit ${status.limit}.`;
    case "ready":
      return null;
  }
}

const MarkmapPreview = lazy(() => import("./MarkmapPreview"), { export: "MarkmapPreview" });

export function MarkdownPreviewPane(props: MarkdownPreviewProps) {
  const workspace = () => props.workspace ?? null;
  const status = createMarkdownDocument(
    () => props.path,
    () => props.visible,
    workspace,
    () => props.source != null,
  );
  const [outlineHidden, setOutlineHidden] = createSignal(
    (() => {
      try {
        return localStorage.getItem("tyller-outline-hidden") === "1";
      } catch {
        return false;
      }
    })(),
  );
  const [wide, setWide] = createSignal(true);

  const [finding, setFinding] = createSignal(false);
  const [revision, setRevision] = createSignal(0);
  const hideOutline = () => {
    setOutlineHidden(true);
    try {
      localStorage.setItem("tyller-outline-hidden", "1");
    } catch {
      /* ignore */
    }
  };
  const showOutline = () => {
    setOutlineHidden(false);
    try {
      localStorage.removeItem("tyller-outline-hidden");
    } catch {
      /* ignore */
    }
  };

  const content = createMemo(() => {
    // Live buffer wins: rendered/split preview the current editor text even
    // when it is dirty and has not been saved to disk yet.
    if (props.source !== undefined && props.source !== null)
      return props.source;
    const current = status();
    return current.kind === "ready" ? current.content : null;
  });
  const [mindMap, setMindMap] = createSignal(false);
  const loaded = createMemo(() => content() !== null);
  createEffect(
    () => [props.path, loaded()] as const,
    ([path, ready]) => {
      setMindMap(ready && markdownMindMap(props.tabId ?? -1, path, untrack(content) ?? ""));
    },
  );
  function selectMap(enabled: boolean) {
    if (props.tabId !== undefined) rememberMarkdownView(props.tabId, props.path, enabled);
    setMindMap(enabled);
  }
  const headings = createMemo<TocHeading[]>(() => {
    const text = content();
    if (text === null || mindMap()) return [];
    return parseHeadings(splitFrontmatter(text).body);
  });
  const frontmatter = createMemo(() => {
    const text = content();
    return text === null || mindMap() ? null : splitFrontmatter(text).frontmatter;
  });
  const lineOffset = createMemo(() => {
    const text = content();
    if (text === null) return 0;
    return splitFrontmatter(text).lineOffset;
  });
  const totalLines = createMemo(() => (content() ?? "").split("\n").length);
  const tree = createMemo(() => {
    const text = content();
    if (text === null || mindMap()) return null;
    const body = splitFrontmatter(text).body;
    try {
      return parseMarkdownForPreview(body);
    } catch {
      return parseMarkdown(body);
    }
  });
  const boundary = createMemo(() =>
    previewBoundary(props.path, props.workspaceRoot ?? null),
  );
  const grant = createAssetGrant(
    () => (content() === null || mindMap() ? null : boundary()),
    workspace,
  );
  let scroll!: HTMLDivElement;
  let body!: HTMLDivElement;
  const [wrap, setWrap] = createSignal<HTMLDivElement>();
  let scrollTop = 0;
  let localImages: ReturnType<typeof renderMarkdown>["localImages"] = [];
  const [activeHeadingId, setActiveHeadingId] = createSignal<
    string | undefined
  >();

  const renderInput = createMemo(() => ({
    tree: tree(),
    path: props.path,
    boundary: boundary(),
  }));

  createEffect(
    () => props.path,
    () => {
      scrollTop = 0;
      scroll.scrollTop = 0;
    },
  );

  createEffect(renderInput, (input) => {
    if (!input.tree) {
      body.replaceChildren();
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
    stampHeadingIds(body, headings());
    setRevision((n) => n + 1);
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

  createEffect(
    () => ({
      visible: props.visible,
      fragment: props.scrollToFragment,
      input: renderInput(),
    }),
    ({ visible, fragment, input }) => {
      if (!visible || !fragment || !input.tree) return;
      stampHeadingIds(body, headings());
      findMarkdownFragment(body, fragment)?.scrollIntoView({ block: "start" });
      props.onFragmentConsumed?.();
    },
  );

  createEffect(
    () => props.visible,
    (visible) => {
      if (visible) return;
      for (const menu of body.querySelectorAll<HTMLButtonElement>(
        'button[aria-expanded="true"]',
      )) {
        menu.click();
      }
      body.querySelector<HTMLDialogElement>("dialog[open]")?.close();
    },
  );

    // Track the last preview the reader touched (capture phase).
  createRenderEffect(
    () => wrap(),
    (el) => {
      if (!el) return;
      const onPointerDown = () => {
        lastTouched = el;
      };
      el.addEventListener("pointerdown", onPointerDown, { capture: true });
      onCleanup(() =>
        el.removeEventListener("pointerdown", onPointerDown, { capture: true }),
      );
    },
  );

  // Track pane width for the outline threshold.
  createRenderEffect(
    () => wrap(),
    (el) => {
      if (!el) return;
      if (typeof ResizeObserver === "undefined") return;
      const observer = new ResizeObserver(([entry]) => {
        setWide(entry.contentRect.width >= OUTLINE_MIN_WIDTH);
      });
      observer.observe(el);
      onCleanup(() => observer.disconnect());
    },
  );

  // Find: open when this preview is the one in use.
  createEffect(() => props.visible, (visible) => {
    if (!visible) return;
    const open = () => setFinding(true);
    const onKeyDown = (event: KeyboardEvent) => {
      if (mindMap()) return;
      if (event.key.toLowerCase() !== "f") return;
      if (!(event.ctrlKey || event.metaKey)) return;
      if (event.shiftKey || event.altKey) return;
      const w = wrap();
      const focused = document.activeElement;
      const inside = !!w && !!focused && w.contains(focused);
      const idle = !focused || focused === document.body;
      if (!inside && !(idle && (lastTouched === w || !lastTouched))) {
        return;
      }
      event.preventDefault();
      open();
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener(MARKDOWN_FIND_EVENT, open as EventListener);
    onCleanup(() => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener(MARKDOWN_FIND_EVENT, open as EventListener);
    });
  });

  onCleanup(() => {
    if (lastTouched === wrap()) lastTouched = null;
  });

  const showOutlinePanel = () =>
    wide() && !outlineHidden() && headings().length > 0;
  const showOutlineToggle = () =>
    wide() && outlineHidden() && headings().length > 0;

  function sourceLineAtTop(): number {
    const el = scroll;
    if (!el) return 1;
    const byId = new Map(headings().map((h) => [h.id, h]));
    const top = el.getBoundingClientRect().top - el.scrollTop;
    const found: { line: number; offset: number }[] = [];
    for (const node of el.querySelectorAll<HTMLElement>(
      "[data-heading-id]",
    )) {
      const heading = byId.get(node.dataset.headingId ?? "");
      if (!heading) continue;
      found.push({
        line: heading.line + lineOffset(),
        offset: node.getBoundingClientRect().top - top,
      });
    }
    const anchors = buildAnchors(found, totalLines(), el.scrollHeight);
    return lineForOffset(anchors, el.scrollTop);
  }

  return (
    <div
      ref={setWrap}
      class={[
        "relative flex h-full w-full overflow-hidden bg-background",
        !props.visible && "pointer-events-none",
      ]
        .filter(Boolean)
        .join(" ")}
      tabindex={-1}
    >
      <Show when={mindMap()}>
        <div class="flex min-w-0 flex-1 flex-col">
          <div class="flex justify-end gap-1 p-2 text-xs">
            <button type="button" class="rounded-md border border-border px-2 py-1" onClick={() => selectMap(false)}>Preview</button>
            <Show when={props.onSetView}>
              <button type="button" onClick={() => selectMap(true)}
                class="rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground">
                Mind map
              </button>
              <button type="button" class="rounded-md border border-border px-2 py-1" onClick={() => {
                selectMap(false);
                props.onSetView?.("raw", 1);
              }}>Source</button>
            </Show>
          </div>
          <div class="min-h-0 flex-1">
            <MarkmapPreview code={content() ?? ""} path={props.path} openFile={props.onOpenFile} />
          </div>
        </div>
      </Show>
      <Show when={finding() && !mindMap()}>
        <MarkdownFindBar
          root={() => body}
          revision={revision()}
          onClose={() => setFinding(false)}
        />
      </Show>
      <Show when={showOutlinePanel()}>
        <aside
          role="navigation"
          aria-label="Document outline"
          class={[
            "order-2 relative shrink-0 overflow-hidden border-s border-border bg-popover/30 px-2.5 py-3 w-[12.5rem]",
            props.reserveCorner ? "pt-11" : "",
          ]
            .filter(Boolean)
            .join(" ")}
        >
          <OnThisPage
            headings={headings()}
            activeHeadingId={activeHeadingId()}
            onNavigate={(h) => {
              const el = body.querySelector<HTMLElement>(
                `[data-heading-id="${CSS.escape(h.id)}"]`,
              );
              if (el) {
                el.scrollIntoView({ block: "start" });
                setActiveHeadingId(h.id);
              }
            }}
            onHide={hideOutline}
          />
        </aside>
      </Show>
      <div
        ref={scroll}
        onScroll={() => {
          scrollTop = scroll.scrollTop;
          const nodes = body.querySelectorAll<HTMLElement>("[data-heading-id]");
          const edge = scroll.getBoundingClientRect().top + 80;
          let current = nodes[0]?.dataset.headingId;
          for (const node of nodes) {
            if (node.getBoundingClientRect().top <= edge)
              current = node.dataset.headingId;
            else break;
          }
          setActiveHeadingId(current);
        }}
        class={[
          mindMap() ? "hidden" : "order-1 min-w-0 flex-1 overflow-auto px-8 py-6 [scroll-padding-top:3rem]",
          props.reserveCorner && !showOutlinePanel() ? "pt-11" : "",
        ]
          .filter(Boolean)
          .join(" ")}
      >
        <Show when={showOutlineToggle() || props.onSetView}>
          <div class="sticky top-0 z-10 float-end -me-4 -mt-2 flex items-center gap-1">
            <Show when={showOutlineToggle()}>
              <button
                type="button"
                onClick={showOutline}
                class="rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground"
                title="Show outline"
              >
                Outline
              </button>
            </Show>
            <Show when={props.onSetView}>
              <button type="button" onClick={() => selectMap(true)}
                class="rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground">
                Mind map
              </button>
              <button
                type="button"
                onClick={() => props.onSetView?.("split", sourceLineAtTop())}
                class="rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground"
                title="Edit with the preview alongside"
              >
                Split
              </button>
              <button
                type="button"
                onClick={() => { selectMap(false); props.onSetView?.("raw", sourceLineAtTop()); }}
                class="rounded-md border border-border bg-popover/90 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:text-foreground"
                title="Switch to raw markdown"
              >
                Raw
              </button>
            </Show>
          </div>
        </Show>
        <Show when={props.source == null && documentMessage(status())}>
          {(message) => (
            <p
              class={[
                "text-[12px]",
                status().kind === "error"
                  ? "text-destructive"
                  : "text-muted-foreground",
              ]}
            >
              {message()}
            </p>
          )}
        </Show>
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
        <Show when={frontmatter()}>
          {(fm) => (
            <section
              aria-label="Frontmatter"
              class="markdown-frontmatter select-text"
            >
              <Show
                when={fm().fields}
                fallback={
                  <pre class="overflow-x-auto font-mono text-[11.5px] text-muted-foreground">
                    {fm().raw}
                  </pre>
                }
              >
                {(fields) => (
                  <dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-0.5">
                    {fields().map(([key, value]) => (
                      <>
                        <dt class="font-mono text-muted-foreground">{key}</dt>
                        <dd class="min-w-0 break-words">{value}</dd>
                      </>
                    ))}
                  </dl>
                )}
              </Show>
            </section>
          )}
        </Show>
        <div
          ref={body}
          class="markdown-body select-text"
        />
      </div>
    </div>
  );
}
