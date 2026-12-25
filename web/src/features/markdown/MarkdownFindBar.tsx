import { createSignal, createEffect, onCleanup } from "solid-js";
import { findMatches, stepMatch } from "./lib/findInPreview";

const ALL = "tyller-md-find";
const CURRENT = "tyller-md-find-current";

function highlights(): HighlightRegistry | null {
  return typeof Highlight !== "undefined" && typeof CSS !== "undefined"
    ? (CSS.highlights ?? null)
    : null;
}

function textNodesOf(root: HTMLElement): Text[] {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeValue) nodes.push(node as Text);
  }
  return nodes;
}

export function MarkdownFindBar(props: {
  root: () => HTMLElement | null | undefined;
  revision: unknown;
  onClose: () => void;
}) {
  const [query, setQuery] = createSignal("");
  const [total, setTotal] = createSignal(0);
  const [current, setCurrent] = createSignal(-1);
  let ranges: Range[] = [];
  let inputRef!: HTMLInputElement;

  createEffect(() => inputRef, () => {
    inputRef?.focus();
  });
  onCleanup(() => {
    highlights()?.delete(ALL);
    highlights()?.delete(CURRENT);
  });

  // Re-run on query/revision changes
  const run = () => {
    const el = props.root();
    const nodes = el ? textNodesOf(el) : [];
    const found = findMatches(
      nodes.map((node) => node.nodeValue ?? ""),
      query(),
    );
    ranges = found.map((match) => {
      const range = document.createRange();
      range.setStart(nodes[match.node], match.start);
      range.setEnd(nodes[match.node], match.end);
      return range;
    });
    const registry = highlights();
    if (registry) {
      if (ranges.length > 0) registry.set(ALL, new Highlight(...ranges));
      else registry.delete(ALL);
    }
    setTotal(ranges.length);
    setCurrent(ranges.length > 0 ? 0 : -1);
  };

  createEffect(() => [props.revision, query()] as const, () => {
    requestAnimationFrame(run);
  });

  // update current highlight
  const updateCurrent = () => {
    const range = ranges[current()];
    const registry = highlights();
    if (!range) {
      registry?.delete(CURRENT);
      return;
    }
    if (registry) registry.set(CURRENT, new Highlight(range));
    else {
      const selection = window.getSelection();
      selection?.removeAllRanges();
      selection?.addRange(range);
    }
    range.startContainer.parentElement?.scrollIntoView({ block: "center", inline: "nearest" });
  };
  createEffect(() => [current(), total()] as const, () => {
    updateCurrent();
  });

  const step = (delta: 1 | -1) => setCurrent(stepMatch(current(), ranges.length, delta));

  return (
    <search class="absolute right-3 top-3 z-20 flex items-center gap-1 rounded-md border border-border bg-popover px-1.5 py-1 text-[12px] shadow-md">
      <input
        ref={inputRef}
        value={query()}
        onInput={(e) => setQuery(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); step(e.shiftKey ? -1 : 1); }
          else if (e.key === "Escape") { e.preventDefault(); props.onClose(); }
        }}
        placeholder="Find in document"
        aria-label="Find in document"
        spellcheck={false}
        class="h-6 w-44 rounded bg-transparent px-1.5 outline-none placeholder:text-muted-foreground/60"
      />
      <span aria-live="polite" class="min-w-[3.25rem] text-center tabular-nums text-muted-foreground">
        {query() ? `${total() === 0 ? 0 : current() + 1}/${total()}` : ""}
      </span>
      <button type="button" onClick={() => step(-1)} disabled={total() === 0} title="Previous match (Shift+Enter)" aria-label="Previous match" class="rounded-md px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40">↑</button>
      <button type="button" onClick={() => step(1)} disabled={total() === 0} title="Next match (Enter)" aria-label="Next match" class="rounded-md px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40">↓</button>
      <button type="button" onClick={props.onClose} title="Close (Esc)" aria-label="Close find" class="rounded-md px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground">✕</button>
    </search>
  );
}
