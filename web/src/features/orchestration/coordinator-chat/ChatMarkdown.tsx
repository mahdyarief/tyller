import { writeClipboardText } from "@/core/textClipboard";
import type { HastNode } from "@/features/markdown/lib/assetPath";
import { parseMarkdown } from "@/features/markdown/markdownContent";
import { renderMarkdown } from "@/features/markdown/renderMarkdown";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import {
  AlertCircleIcon,
  Copy01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { createEffect, createMemo, createSignal, getOwner, Show } from "solid-js";
import { shortenRefs } from "../PathText";

const allowed = new Set(
  "p h1 h2 h3 h4 h5 h6 strong em del ul ol li pre code br hr blockquote table thead tbody tr th td".split(
    " ",
  ),
);

// A reply has no workspace file or image authority. Only pass web links
// through to the preview's external link handler. Drop author attributes.
function chatTree(node: HastNode, links: boolean): HastNode {
  if (node.type === "text") return node;
  if (node.tagName === "img")
    return { type: "text", value: String(node.properties?.alt ?? "") };
  const children = node.children?.map(child => chatTree(child, links));
  const href = String(node.properties?.href ?? "");
  if (links && node.tagName === "a" && /^https?:\/\//i.test(href))
    return { type: "element", tagName: "a", properties: { href }, children };
  return {
    type: node.type,
    tagName: node.tagName && allowed.has(node.tagName) ? node.tagName : "span",
    children,
  };
}

export function renderChatText(box: HTMLElement, text: string, signal: AbortSignal, links = false) {
  try {
    const { fragment } = renderMarkdown(chatTree(parseMarkdown(text), links), {
      path: "", boundary: "", signal,
    });
    if (links) {
      for (const p of fragment.querySelectorAll("p"))
        p.className = "w-full min-w-0";
      for (const code of fragment.querySelectorAll("code")) {
        code.classList.add("[overflow-wrap:anywhere]");
        if (!code.closest("pre")) code.classList.add("bg-koma-active");
      }
    }
    box.replaceChildren(fragment);
  } catch {
    box.textContent = text;
  }
}

const prose = "min-w-0 max-w-full space-y-1.5 [overflow-wrap:anywhere] [&_a]:underline [&_blockquote]:border-l-2 [&_blockquote]:pl-2 [&_ol]:list-decimal [&_ol]:pl-8 [&_ul]:list-disc [&_ul]:pl-6 [&_pre]:max-w-full [&_pre]:overflow-x-auto [&_pre]:whitespace-pre [&_table]:block [&_table]:overflow-x-auto [&_td]:border [&_th]:border [&_td]:px-2 [&_th]:px-2 [&_:is(h1,h2,h3,h4,h5,h6)]:text-[1.05em] [&_:is(h1,h2,h3,h4,h5,h6)]:font-semibold";

/** The same Markdown without its own copy button. */
export function ChatProse(props: { text: string }) {
  let box!: HTMLDivElement;
  createEffect(() => props.text, (text) => {
    const controller = new AbortController();
    renderChatText(box, text, controller.signal, true);
    return () => controller.abort();
  });
  return <div ref={box} class={prose} />;
}

export function ChatMarkdown(props: { text: string; report?: boolean }) {
  const owner = getOwner();
  let box!: HTMLDivElement;
  const [expanded, setExpanded] = createSignal(false);
  const [copied, setCopied] = createSignal("");
  const copyLabel = () =>
    copied() || (props.report ? "Copy report" : "Copy answer");
  let resetTimer: ReturnType<typeof setTimeout> | undefined;
  let attempt = 0;
  async function copy() {
    const current = ++attempt;
    clearTimeout(resetTimer);
    try {
      await writeClipboardText(props.text);
      if (attempt !== current) return;
      setCopied("Copied");
      resetTimer = setTimeout(() => setCopied(""), 1500);
    } catch {
      if (attempt === current) setCopied("Copy failed");
    }
  }
  const [long, setLong] = createSignal(false);
  const markdown = createMemo(() => props.text);
  createEffect(
    markdown,
    (text) => {
      const controller = new AbortController();
      setCopied("");
      renderChatText(box, text, controller.signal, true);
      if (props.report) {
        controller.signal.addEventListener("abort", shortenRefs(box, owner));
        const measure = () =>
          setLong(
            box.scrollHeight > 96 ||
              text.length > 360 ||
              text.split("\n").length > 5,
          );
        measure();
        const observer =
          typeof ResizeObserver !== "undefined"
            ? new ResizeObserver(measure)
            : undefined;
        observer?.observe(box);
        controller.signal.addEventListener("abort", () =>
          observer?.disconnect(),
        );
      }
      return () => {
        attempt++;
        clearTimeout(resetTimer);
        controller.abort();
      };
    },
  );
  return (
    <div class={`relative min-w-0 max-w-full pr-9 pointer-coarse:pr-11 ${props.report ? "text-xs" : "text-[13px] leading-5 text-koma-fg"}`}>
      <div
        ref={box}
        class={
          prose +
          (long() && !expanded() ? " max-h-24 overflow-hidden" : "")
        }
      />
      <div class="flex items-center">
        <Show when={long()}>
          <Button
            variant="ghost"
            size="sm"
            aria-expanded={expanded() ? "true" : "false"}
            onClick={() => setExpanded(!expanded())}
          >
            {expanded() ? "Collapse report" : "Expand report"}
          </Button>
        </Show>
        <button
          type="button"
          class="hit-area absolute right-0 pointer-coarse:right-2 top-0 grid size-7 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:text-foreground"
          aria-label={copyLabel()}
          title={copyLabel()}
          onClick={copy}
        >
          <Icon
            icon={
              copied() === "Copied"
                ? Tick02Icon
                : copied() === "Copy failed"
                  ? AlertCircleIcon
                  : Copy01Icon
            }
            size={15}
            strokeWidth={2}
          />
        </button>
      </div>
    </div>
  );
}
