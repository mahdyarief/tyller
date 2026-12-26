import { Transformer, type ITransformResult } from "markmap-lib/no-plugins";
import { pluginFrontmatter } from "markmap-lib/plugins";
import { defaultOptions, deriveOptions, Markmap } from "markmap-view";
import rehypeRaw from "rehype-raw";
import rehypeSanitize from "rehype-sanitize";
import { unified } from "unified";
import type { HastNode } from "./assetPath";
import { markdownSchema, classifyLink } from "../markdownContent";
import { mermaidConfig } from "../loadMermaid";

type Node = ITransformResult["root"];
const transformer = new Transformer([pluginFrontmatter]);
const sanitizer = unified()
  .use(rehypeRaw)
  .use(rehypeSanitize, markdownSchema)
  .freeze();
const labels = new Set([
  "a",
  "b",
  "br",
  "code",
  "del",
  "em",
  "i",
  "kbd",
  "mark",
  "p",
  "pre",
  "s",
  "strong",
  "sub",
  "sup",
  "table",
  "tbody",
  "td",
  "th",
  "thead",
  "tr",
  "u",
]);

function appendLabel(parent: HTMLElement, node: HastNode, path: string) {
  if (node.type === "text") {
    parent.append(node.value ?? "");
    return;
  }
  const tag = node.tagName ?? "";
  if (tag === "img") parent.append(String(node.properties?.alt ?? ""));
  const element = labels.has(tag) ? document.createElement(tag) : parent;
  if (element !== parent) parent.append(element);
  if (element instanceof HTMLAnchorElement) {
    const link = classifyLink(path, String(node.properties?.href ?? ""));
    if (link) {
      element.setAttribute("href", link.href);
      element.rel = "noreferrer";
    }
  }
  for (const child of node.children ?? []) appendLabel(element, child, path);
}

function sanitizeLabel(html: string, path: string) {
  const tree = sanitizer.runSync({
    type: "root",
    children: [{ type: "raw", value: html }],
  });
  const container = document.createElement("div");
  appendLabel(container, tree, path);
  return container.innerHTML;
}

export function parseMarkmap(code: string, path: string) {
  if (code.length > 100_000)
    throw new Error("Mind maps support up to 100,000 characters");
  const result = transformer.transform(code.replace(/^\uFEFF/, ""));
  const nodes = [result.root];
  let hasText = false;
  for (const node of nodes) {
    if (nodes.length > 500)
      throw new Error("Mind maps support up to 500 nodes");
    node.content = sanitizeLabel(node.content, path);
    if (node.content.trim()) hasText = true;
    nodes.push(...node.children);
  }
  if (!hasText) throw new Error("Add a heading or list to create a mind map");
  const options = result.frontmatter?.markmap ?? {};
  const { themeVariables: theme } = mermaidConfig();
  const colors = options.color?.filter((value) => CSS.supports("color", value));
  const color = colors?.length
    ? colors
    : theme.xyChart.plotColorPalette.split(",");
  return {
    root: result.root,
    options: {
      ...defaultOptions,
      maxWidth: 320,
      duration: 0,
      ...deriveOptions({ ...options, color }),
      style: () => `.markmap {
        --markmap-font: 400 16px/1.4 ${getComputedStyle(document.body).fontFamily};
        --markmap-text-color: ${theme.textColor};
        --markmap-circle-open-bg: ${theme.background};
        --markmap-code-bg: ${theme.mainBkg};
        --markmap-code-color: ${theme.textColor};
        --markmap-a-color: ${theme.primaryBorderColor};
        --markmap-a-hover-color: ${theme.primaryBorderColor};
      }
      .markmap-foreign { overflow-wrap: anywhere; }
      .markmap-foreign pre { white-space: pre-wrap; }`,
    },
  };
}

function preserveFolds(previous: Node, next: Node) {
  if (previous.content !== next.content) return;
  if (previous.payload?.fold !== undefined) {
    next.payload = { ...next.payload, fold: previous.payload.fold };
  }
  next.children.forEach((child, index) => {
    const match = previous.children[index];
    if (match) preserveFolds(match, child);
  });
}

const expandLevels = new WeakMap<Markmap, number>();

export async function updateMarkmap(map: Markmap, code: string, path: string) {
  const { root, options } = parseMarkmap(code, path);
  const previous = map.state.data;
  const level = options.initialExpandLevel;
  if (previous && expandLevels.get(map) === level) {
    preserveFolds(previous, root);
    options.initialExpandLevel = -1;
  }
  expandLevels.set(map, level);
  await map.setData(root, options);
  if (!previous) await map.fit();
}

export function createMarkmap(
  svg: SVGSVGElement,
  onZoom: (scale: number) => void,
) {
  const map = Markmap.create(svg);
  map.zoom.on("zoom.scale", (event) => onZoom(event.transform.k));
  return map;
}

export async function foldMarkmap(map: Markmap, fold: boolean) {
  const root = map.state.data;
  if (!root) return;
  const nodes: Node[] = [root];
  for (const node of nodes) {
    node.payload = { ...node.payload, fold: fold && node !== root ? 1 : 0 };
    nodes.push(...node.children);
  }
  await map.renderData();
  await map.fit();
}

function rasterLabels(source: SVGElement, clone: SVGSVGElement) {
  const originals = source.querySelectorAll("foreignObject");
  clone.querySelectorAll("foreignObject").forEach((foreign, index) => {
    const label = originals[index];
    const matrix = label.getScreenCTM();
    if (!matrix) throw new Error("Mind map is hidden");
    const inverse = matrix.inverse();
    const group = document.createElementNS(source.namespaceURI, "g");
    const walker = document.createTreeWalker(label, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    while (walker.nextNode()) {
      const text = walker.currentNode;
      if (!text.parentElement) continue;
      const style = getComputedStyle(text.parentElement);
      const value = text.textContent ?? "";
      for (const match of value.matchAll(/\S+|\s+/gu)) {
        const start = match.index;
        range.setStart(text, start);
        range.setEnd(text, start + match[0].length);
        const rect = range.getBoundingClientRect();
        if (!rect.width || !rect.height) continue;
        const point = new DOMPoint(rect.left, rect.bottom).matrixTransform(inverse);
        const word = document.createElementNS(source.namespaceURI, "text");
        word.setAttribute("x", String(point.x));
        word.setAttribute("y", String(point.y - parseFloat(style.fontSize) * 0.18));
        word.setAttribute("fill", style.color);
        word.setAttribute("font-family", style.fontFamily);
        word.setAttribute("font-size", style.fontSize);
        word.setAttribute("font-weight", style.fontWeight);
        word.setAttribute("font-style", style.fontStyle);
        word.textContent = match[0];
        group.append(word);
      }
    }
    foreign.replaceWith(group);
  });
}

export function exportMarkmap(map: Markmap, raster = false) {
  const { x1, x2, y1, y2 } = map.state.rect;
  const element = map.svg.node();
  if (!element) throw new Error("Mind map is closed");
  const svg = element.cloneNode(true) as SVGSVGElement;
  if (raster) rasterLabels(element, svg);
  svg.querySelector("g")?.removeAttribute("transform");
  svg.setAttribute(
    "viewBox",
    `${x1 - 12} ${y1 - 12} ${x2 - x1 + 24} ${y2 - y1 + 24}`,
  );
  svg.setAttribute("width", String(x2 - x1 + 24));
  svg.setAttribute("height", String(y2 - y1 + 24));
  return new XMLSerializer().serializeToString(svg);
}
