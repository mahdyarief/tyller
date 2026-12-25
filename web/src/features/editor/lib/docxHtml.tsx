
const ALLOWED_TAGS = new Set([
  "a", "blockquote", "br", "caption", "code", "del", "em", "h1", "h2", "h3",
  "h4", "h5", "h6", "hr", "img", "li", "ol", "p", "pre", "s", "strong",
  "sub", "sup", "table", "tbody", "td", "th", "thead", "tr", "u", "ul",
]);

const TEXT_NODE = 3;
const ELEMENT_NODE = 1;

export type DocNode = {
  readonly nodeType: number;
  readonly textContent: string | null;
  readonly tagName?: string;
  readonly childNodes: ArrayLike<DocNode>;
  getAttribute?(name: string): string | null;
};

export function renderDocxNodes(nodes: ArrayLike<DocNode>): any[] {
  return Array.from(nodes).map((node, index) => renderNode(node, `docx-${index}`));
}

function renderChildren(node: DocNode, key: string): any[] {
  return Array.from(node.childNodes).map((child, index) =>
    renderNode(child, `${key}-${index}`),
  );
}

function safeLink(value: string | null): string | null {
  if (!value) return null;
  try {
    const url = new URL(value);
    return ["http:", "https:", "mailto:"].includes(url.protocol) ? value : null;
  } catch {
    return null;
  }
}

function tdProps(node: DocNode): Record<string, number> {
  const result: Record<string, number> = {};
  const colspan = node.getAttribute?.("colspan") ?? node.getAttribute?.("colSpan");
  const rowspan = node.getAttribute?.("rowspan") ?? node.getAttribute?.("rowSpan");
  if (colspan && /^\d{1,3}$/.test(colspan)) {
    result.colSpan = Number(colspan);
  }
  if (rowspan && /^\d{1,3}$/.test(rowspan)) {
    result.rowSpan = Number(rowspan);
  }
  return result;
}

function renderNode(node: DocNode, key: string): any {
  if (node.nodeType === TEXT_NODE) return node.textContent;
  if (node.nodeType !== ELEMENT_NODE || !node.tagName) return null;
  const attr = (name: string) => node.getAttribute?.(name) ?? null;
  const tag = node.tagName.toLowerCase();
  if (!ALLOWED_TAGS.has(tag)) return <>{renderChildren(node, key)}</>;

  if (tag === "img") {
    const src = attr("src") ?? "";
    if (!/^data:image\/(png|jpeg|gif|webp);base64,/i.test(src)) return null;
    return <img src={src} alt={attr("alt") ?? ""} class="max-h-[70vh] max-w-full object-contain" />;
  }
  if (tag === "br") return <br />;
  if (tag === "hr") return <hr />;

  const children = renderChildren(node, key);
  if (tag === "a") {
    const href = safeLink(attr("href"));
    return href ? (
      <a href={href} target="_blank" rel="noopener noreferrer">{children}</a>
    ) : (
      <>{children}</>
    );
  }

  switch (tag) {
    case "blockquote": return <blockquote>{children}</blockquote>;
    case "caption": return <caption>{children}</caption>;
    case "code": return <code>{children}</code>;
    case "del": return <del>{children}</del>;
    case "em": return <em>{children}</em>;
    case "h1": return <h1>{children}</h1>;
    case "h2": return <h2>{children}</h2>;
    case "h3": return <h3>{children}</h3>;
    case "h4": return <h4>{children}</h4>;
    case "h5": return <h5>{children}</h5>;
    case "h6": return <h6>{children}</h6>;
    case "li": return <li>{children}</li>;
    case "ol": return <ol>{children}</ol>;
    case "p": return <p>{children}</p>;
    case "pre": return <pre>{children}</pre>;
    case "s": return <s>{children}</s>;
    case "strong": return <strong>{children}</strong>;
    case "sub": return <sub>{children}</sub>;
    case "sup": return <sup>{children}</sup>;
    case "table": return <table>{children}</table>;
    case "tbody": return <tbody>{children}</tbody>;
    case "td": return <td {...tdProps(node)}>{children}</td>;
    case "th": return <th {...tdProps(node)}>{children}</th>;
    case "thead": return <thead>{children}</thead>;
    case "tr": return <tr>{children}</tr>;
    case "u": return <u>{children}</u>;
    case "ul": return <ul>{children}</ul>;
    default: return <>{children}</>;
  }
}
