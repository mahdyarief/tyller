import "./markdown-preview.css";
import { openExternalUrl } from "@/core/externalLink";
import { writeClipboardText } from "@/core/textClipboard";
import { cn } from "@/core/utils";
import type { HastNode } from "@/features/markdown/lib/assetPath";
import type { CalloutKind } from "@/features/markdown/lib/callouts";
import { buttonVariants } from "@/ui/button";
import { toast } from "@/ui/toast";
import {
  Alert02Icon,
  ArrowRight01Icon,
  BulbIcon,
  CheckmarkCircle01Icon,
  CopyIcon,
  InformationCircleIcon,
  Message02Icon,
  StopCircleIcon,
  TerminalIcon,
} from "@hugeicons/core-free-icons";
import { classifyImage, classifyLink } from "./markdownContent";
import { downloadImage } from "./markdownDownloads";
import { codeIcon, previewIcon } from "./markdownIcons";
import { wrapMarkdownTable } from "./markdownTable";

type Link = NonNullable<ReturnType<typeof classifyLink>>;
type RenderOptions = {
  path: string;
  boundary: string;
  openFile?: (path: string, pin?: boolean, fragment?: string) => void;
  runCommand?: (command: string) => boolean;
  signal: AbortSignal;
};

const callouts: Record<
  CalloutKind,
  { title: string; icon: Parameters<typeof codeIcon>[0] }
> = {
  note: { title: "Note", icon: InformationCircleIcon },
  tip: { title: "Tip", icon: BulbIcon },
  important: { title: "Important", icon: Message02Icon },
  warning: { title: "Warning", icon: Alert02Icon },
  caution: { title: "Caution", icon: StopCircleIcon },
};

const attributes: Record<string, string> = {
  ariaDescribedBy: "aria-describedby",
  ariaLabel: "aria-label",
  ariaLabelledBy: "aria-labelledby",
  colSpan: "colspan",
  dataFootnoteBackref: "data-footnote-backref",
  dataFootnoteRef: "data-footnote-ref",
  dataFootnotes: "data-footnotes",
  dataMarkdownHeading: "data-markdown-heading",
  dir: "dir",
  height: "height",
  id: "id",
  lang: "lang",
  open: "open",
  rowSpan: "rowspan",
  start: "start",
  title: "title",
  width: "width",
};

const posixShell = new Set([
  "bash",
  "sh",
  "zsh",
  "shell",
  "console",
  "shellscript",
]);
const psShell = new Set(["powershell", "pwsh", "ps1", "ps"]);
const cmdShell = new Set(["cmd", "bat", "batch"]);

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
) {
  const result = document.createElement(tag);
  if (className) result.className = className;
  if (text !== undefined) result.textContent = text;
  return result;
}

function feedback(button: HTMLButtonElement, signal: AbortSignal) {
  const original = Array.from(button.childNodes);
  let timer: number | undefined;
  function clear() {
    window.clearTimeout(timer);
    button.replaceChildren(...original);
    signal.removeEventListener("abort", clear);
  }
  return (...content: (string | Node)[]) => {
    if (signal.aborted) return;
    clear();
    button.replaceChildren(...content);
    timer = window.setTimeout(clear, 1500);
    signal.addEventListener("abort", clear, { once: true });
  };
}

function nodeText(node: HastNode): string {
  if (node.type === "text") return node.value ?? "";
  return node.children?.map(nodeText).join("") ?? "";
}

function mermaidBlock(text: string, signal: AbortSignal) {
  const holder = element("div", "markdown-diagram");
  // The source shows until the lazy viewer takes over, or if it cannot load.
  holder.append(
    element(
      "pre",
      "overflow-x-auto font-mono text-[11.5px] text-muted-foreground",
      text,
    ),
  );
  void import("./MermaidBlock")
    .then((m) => {
      if (!signal.aborted) m.mountMermaidBlock(holder, text, signal);
    })
    .catch(() => {});
  return holder;
}

function mathBlock(code: HastNode, text: string, options: RenderOptions) {
  const display = code.properties?.dataMath === "display";
  const span = element(
    display ? "div" : "span",
    display ? "math-display" : "math-inline",
  );
  // KaTeX is a pinned lazy dependency (styles imported in
  // markdown/katexStyles.ts); loaded on demand, source text is the
  // fallback so nothing disappears.
  void import("@/features/markdown/lib/katexStyles");
  void import("katex")
    .then((mod) => {
      const katex = (mod as { default?: unknown }).default ?? mod;
      const renderToString = (katex as { renderToString?: unknown })
        .renderToString;
      if (typeof renderToString !== "function" || options.signal.aborted)
        return;
      span.innerHTML = (renderToString as (t: string, o: object) => string)(
        text,
        { displayMode: display, throwOnError: false },
      );
    })
    .catch(() => {});
  span.textContent = text;
  return span;
}

function codeBlock(code: HastNode, language: string, options: RenderOptions) {
  const text = nodeText(code).replace(/\n$/, "");
  const lower = language.toLowerCase();
  if (lower === "mermaid") return mermaidBlock(text, options.signal);
  const prompt = posixShell.has(lower)
    ? "$"
    : psShell.has(lower)
      ? "PS>"
      : cmdShell.has(lower)
        ? ">"
        : null;
  const label = posixShell.has(lower)
    ? "bash"
    : lower === "pwsh" || lower === "ps1"
      ? "powershell"
      : lower === "bat" || lower === "batch"
        ? "cmd"
        : lower;
  const card = element(
    "div",
    prompt
      ? "markdown-code bg-muted/40"
      : "markdown-code bg-muted/30",
  );
  const header = element(
    "div",
    prompt
      ? "flex items-center justify-between gap-2 px-3 py-1.5"
      : "flex items-center justify-between gap-2 border-b border-border/40 bg-muted/20 px-3 py-1",
  );
  header.append(
    element(
      "span",
      "font-mono text-[10px] uppercase tracking-wide text-muted-foreground",
      label,
    ),
  );
  const actions = element("div", "flex items-center gap-1");
  const copy = element(
    "button",
    cn(
      buttonVariants({
        size: "icon",
        variant: "ghost",
        class: "size-5 shrink-0 text-muted-foreground hover:text-foreground",
      }),
    ),
  );
  copy.type = "button";
  copy.setAttribute("aria-label", "Copy code");
  copy.append(codeIcon(CopyIcon, 16));
  const copied = feedback(copy, options.signal);
  copy.addEventListener("click", () => {
    void writeClipboardText(text)
      .then(() => copied(codeIcon(CheckmarkCircle01Icon, 16)))
      .catch((error) =>
        toast.error("Couldn't copy", { description: String(error) }),
      );
  });

  if (prompt) {
    const run = element(
      "button",
      cn(
        buttonVariants({
          size: "sm",
          variant: "ghost",
          class:
            "h-5 gap-1 px-1.5 text-[10px] font-medium text-muted-foreground hover:text-foreground",
        }),
      ),
    );
    run.type = "button";
    run.title = "Run in active terminal";
    run.setAttribute("aria-label", run.title);
    run.append(codeIcon(ArrowRight01Icon, 11, 1.75), "Run");
    const sent = feedback(run, options.signal);
    run.addEventListener("click", () => {
      if (options.runCommand?.(text))
        sent(codeIcon(TerminalIcon, 11, 1.75), "Sent");
    });
    actions.append(run);
  }
  actions.append(copy);
  header.append(actions);
  const pre = element(
    "pre",
    prompt
      ? "overflow-x-auto"
      : undefined,
  );
  if (prompt) {
    pre.classList.add(
      text.includes("\n") ? "whitespace-pre" : "whitespace-pre-wrap",
    );
    for (const line of text.split("\n")) {
      const row = element("span", "flex");
      const prefix = element(
        "span",
        "mr-2 select-none text-muted-foreground",
        prompt,
      );
      prefix.setAttribute("aria-hidden", "true");
      row.append(prefix, element("span", undefined, line));
      pre.append(row);
    }
  } else {
    pre.textContent = text;
    void import("@/core/codeHighlight")
      .then(({ highlight }) =>
        options.signal.aborted ? null : highlight(text, lower),
      )
      .then((nodes) => {
        if (!nodes || options.signal.aborted) return;
        const highlighted = document.createDocumentFragment();
        for (const node of nodes) {
          highlighted.append(
            node.kind === "break"
              ? document.createTextNode("\n")
              : element("span", node.cls, node.value),
          );
        }
        pre.replaceChildren(highlighted);
      })
      .catch(() => {});
  }
  const body = element(
    "div",
    prompt ? "border-t border-border/40 bg-background/40" : "overflow-x-auto",
  );
  body.append(pre);
  card.append(header, body);
  return card;
}

function configureLink(
  anchor: HTMLAnchorElement,
  link: Link,
  options: RenderOptions,
) {
  anchor.setAttribute("href", link.href);
  anchor.rel = "noreferrer";
  const activate = (event: MouseEvent) => {
    if (event.defaultPrevented) return;
    event.preventDefault();
    if (options.signal.aborted) return;
    // Middle-click may open external links, but must never navigate the webview.
    if (event.type === "auxclick") {
      if (event.button !== 1 || link.kind !== "external") return;
    } else if (event.button !== 0) return;
    event.stopPropagation();
    if (link.kind === "local") {
      options.openFile?.(link.path, true, link.fragment);
      return;
    }
    void openExternalUrl(link.href, (opened) => {
      if (!opened && !options.signal.aborted) {
        toast.error("Could not open link", {
          id: "markdown-open-link",
          description: "Copy the link address or check your default app.",
        });
      }
    });
  };
  anchor.addEventListener("click", activate);
  anchor.addEventListener("auxclick", activate);
}

export function renderMarkdown(tree: HastNode, options: RenderOptions) {
  const localImages: Array<{ image: HTMLImageElement; path: string }> = [];
  let tableCount = 0;
  function visit(node: HastNode, insideLink = false): Node {
    if (node.type === "text") return document.createTextNode(node.value ?? "");
    if (!node.tagName) return document.createDocumentFragment();
    const tag = node.tagName;
    const props = node.properties ?? {};

    if (tag === "img") {
      const image = classifyImage(
        options.path,
        options.boundary,
        String(props.src ?? ""),
      );
      const alt = String(props.alt ?? "");
      if (image?.kind === "remote") {
        if (insideLink)
          return element("span", undefined, alt || "Remote image");
        const link = element(
          "a",
          undefined,
          alt ? `Open image in browser: ${alt}` : "Open image in browser",
        );
        configureLink(link, { kind: "external", href: image.url }, options);
        return link;
      }

      const holder = element(
        "span",
        "markdown-image",
      );
      const unavailable = element(
        "span",
        "text-muted-foreground text-xs italic",
        "Image not available",
      );
      if (alt) unavailable.title = alt;
      if (!image) {
        holder.append(unavailable);
        return holder;
      }

      const img = element("img");
      img.alt = alt;
      if (typeof props.title === "string") img.title = props.title;
      for (const dimension of ["width", "height"] as const) {
        const value = props[dimension];
        if (typeof value === "number")
          img.setAttribute(dimension, String(value));
      }
      const download = element("button", "markdown-image-download");
      download.type = "button";
      download.append(previewIcon("download"));
      download.title = "Download image";
      download.setAttribute("aria-label", download.title);
      download.hidden = true;
      const path = image.kind === "local" ? image.path : undefined;
      download.addEventListener("auxclick", (event) => {
        event.preventDefault();
        event.stopPropagation();
      });
      download.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation();
        void downloadImage(img, options.signal, path);
      });
      img.addEventListener("error", () => {
        img.hidden = true;
        unavailable.hidden = false;
        download.hidden = true;
      });
      img.addEventListener("load", () => {
        img.hidden = false;
        unavailable.hidden = true;
        download.hidden = false;
      });
      unavailable.hidden = true;
      if (image.kind === "local") {
        localImages.push({ image: img, path: image.path });
      } else {
        img.src = image.url;
      }
      const overlay = element("span", "markdown-image-overlay");
      overlay.setAttribute("aria-hidden", "true");
      holder.append(img, unavailable, overlay, download);
      return holder;
    }

    if (tag === "pre") {
      const code = node.children?.find((child) => child.tagName === "code");
      const lang = String(code?.properties?.className ?? "").match(
        /language-([^\s,]+)/,
      )?.[1];
      if (code && lang) return codeBlock(code, lang, options);
    }

    if (tag === "code" && props.dataMath)
      return mathBlock(node, nodeText(node).trim(), options);

    const callout = callouts[props.dataCallout as CalloutKind];
    const result = document.createElement(callout ? "div" : tag);
    if (callout) {
      result.className = "markdown-callout";
      result.dataset.callout = String(props.dataCallout);
      result.setAttribute("role", "note");
      result.setAttribute("aria-label", callout.title);
      const title = element("p", "markdown-callout-title");
      title.append(codeIcon(callout.icon, 16), callout.title);
      result.append(title);
    }
    if (tag === "pre") result.className = "markdown-pre";
    if (tag === "li" && String(props.className).includes("task-list-item"))
      result.className = "markdown-task";
    for (const [property, value] of Object.entries(props)) {
      if (!Object.hasOwn(attributes, property)) continue;
      const attribute = attributes[property];
      if (value === true) result.setAttribute(attribute, "");
      else if (typeof value === "string" || typeof value === "number")
        result.setAttribute(attribute, String(value));
      else if (Array.isArray(value))
        result.setAttribute(attribute, value.join(" "));
    }
    if (
      props.align === "left" ||
      props.align === "right" ||
      props.align === "center"
    ) {
      result.style.textAlign = props.align;
    }
    if (result instanceof HTMLInputElement) {
      result.type = "checkbox";
      result.disabled = true;
      result.checked = props.checked === true;
      result.setAttribute(
        "aria-label",
        result.checked ? "Completed task" : "Incomplete task",
      );
    }
    if (result instanceof HTMLAnchorElement) {
      const link = classifyLink(options.path, String(props.href ?? ""));
      if (link) configureLink(result, link, options);
    }

    for (const child of node.children ?? []) {
      result.append(visit(child, insideLink || tag === "a"));
    }
    if (
      result.className === "markdown-task" &&
      result.querySelector<HTMLInputElement>("input")?.checked
    )
      result.dataset.done = "";
    if (result instanceof HTMLTableElement) {
      tableCount += 1;
      return wrapMarkdownTable(
        result,
        options.signal,
        options.path,
        tableCount,
      );
    }
    return result;
  }

  const fragment = document.createDocumentFragment();
  for (const child of tree.children ?? []) fragment.append(visit(child));
  return { fragment, localImages };
}
