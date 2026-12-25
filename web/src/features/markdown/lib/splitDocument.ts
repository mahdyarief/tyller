// Split-view helpers: map rendered headings back to source lines.
// Unified positions (node.position.start.line) survive remark-rehype when
// present; headings without positions fall back to a source scan by text.

import type { HastNode } from "./assetPath";

export function headingText(node: HastNode): string {
  if (node.type === "text") return node.value ?? "";
  return node.children?.map(headingText).join("") ?? "";
}

type WithPosition = HastNode & {
  position?: { start?: { line?: number } };
};

function nodeLine(node: HastNode): number | null {
  const line = (node as WithPosition).position?.start?.line;
  return typeof line === "number" && line >= 1 ? line : null;
}

/** 1-based source line of `needle` at or after `fromLine` (1-based), else null. */
export function lineOfHeadingText(
  sourceLines: readonly string[],
  needle: string,
  fromLine: number,
): number | null {
  const target = needle.trim();
  if (!target) return null;
  for (let i = Math.max(0, fromLine - 1); i < sourceLines.length; i++) {
    const stripped = sourceLines[i]
      .replace(/^#{1,6}\s+/, "")
      .replace(/\s+#+\s*$/, "")
      .replace(/[*_`]/g, "")
      .trim();
    if (stripped === target) return i + 1;
  }
  return null;
}

export type HeadingAnchorInfo = {
  level: number;
  text: string;
  line: number | null;
};

/** Headings in document order with 1-based source lines (body offset applied). */
export function collectHeadingLines(
  tree: HastNode,
  source: string,
  bodyLineOffset = 0,
): HeadingAnchorInfo[] {
  const sourceLines = source.split("\n");
  const out: HeadingAnchorInfo[] = [];
  let searchFrom = 1;
  const visit = (node: HastNode) => {
    if (node.type === "element" && /^h[1-6]$/.test(node.tagName ?? "")) {
      const text = headingText(node).trim();
      let line = nodeLine(node);
      if (line !== null) line += bodyLineOffset;
      else if (text) {
        line = lineOfHeadingText(sourceLines, text, searchFrom);
      }
      if (line !== null && line >= searchFrom) searchFrom = line + 1;
      else if (line !== null) searchFrom = Math.max(searchFrom, line);
      out.push({ level: Number(node.tagName?.[1] ?? "1"), text, line });
      return;
    }
    node.children?.forEach(visit);
  };
  visit(tree);
  return out;
}
