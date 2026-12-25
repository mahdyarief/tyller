import type { HastNode } from "./assetPath";

const MARKER = /^\[!(note|tip|important|warning|caution)\][ \t]*(?:\n|$)/i;

export type CalloutKind =
  | "note"
  | "tip"
  | "important"
  | "warning"
  | "caution";

function startsNewLine(node: HastNode | undefined): boolean {
  return node?.type === "text" && !!node.value?.startsWith("\n");
}

function markCallout(quote: HastNode) {
  const paragraph = quote.children?.find((node) => node.type === "element");
  if (paragraph?.tagName !== "p") return;
  const [first, ...rest] = paragraph.children ?? [];
  const match = first?.type === "text" && MARKER.exec(first.value ?? "");
  if (!match) return;

  // The marker must have its line to itself: "[!NOTE] **text**" does not.
  const text = first.value?.slice(match[0].length) ?? "";
  let remaining = text ? [{ ...first, value: text }, ...rest] : rest;
  if (!match[0].endsWith("\n") && rest.length > 0) {
    // Two spaces after the marker make a hard break.
    if (rest[0].tagName !== "br" || !startsNewLine(rest[1])) return;
    remaining = rest.slice(1);
  }
  const others = quote.children?.filter((node) => node !== paragraph) ?? [];
  if (!remaining.length && !others.some((node) => node.type === "element"))
    return;

  paragraph.children = remaining;
  quote.children = remaining.length ? quote.children : others;
  quote.properties = {
    ...quote.properties,
    dataCallout: match[1].toLowerCase(),
  };
}

/**
 * Marks GitHub alerts (`> [!NOTE]`) for the renderer and drops their marker.
 * As on GitHub, only top-level quotes with content count; the rest stay quotes.
 * Runs after sanitizing, so a document cannot set the mark itself.
 */
export function rehypeCallouts() {
  return (tree: HastNode) => {
    for (const node of tree.children ?? [])
      if (node.tagName === "blockquote") markCallout(node);
  };
}
