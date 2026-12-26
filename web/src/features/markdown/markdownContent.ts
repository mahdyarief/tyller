import { isExternalUrl } from "@/core/externalLink";
import { checkReadable } from "@/core/pathReadPolicy";
import {
  type HastNode,
  isAllowedLocalImage,
  resolveRelativeAsset,
} from "@/features/markdown/lib/assetPath";
import { rehypeCallouts } from "@/features/markdown/lib/callouts";
import { rehypeHeadingAnchors } from "@/features/markdown/lib/headingAnchors";
import {
  escapeLooseDollars,
  mathSyntaxOf,
  rehypeMarkMath,
} from "@/features/markdown/lib/math";
import rehypeRaw from "rehype-raw";
import rehypeSanitize, { defaultSchema } from "rehype-sanitize";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";

export const markdownSchema = {
  ...defaultSchema,
  clobberPrefix: "",
  attributes: {
    ...defaultSchema.attributes,
    // data-math marks math nodes for the renderer; data-source-line feeds
    // split-view scroll sync. Both are inert text attributes.
    "*": [
      ...(defaultSchema.attributes?.["*"] ?? []),
      "dataMath",
      "dataSourceLine",
    ],
  },
  protocols: {
    ...defaultSchema.protocols,
    src: ["http", "https", "data"],
    href: ["http", "https", "mailto", "tel"],
  },
};

const processor = unified()
  .use(remarkParse)
  .use(remarkGfm)
  .use(remarkRehype, { allowDangerousHtml: true })
  .use(rehypeRaw)
  .use(rehypeSanitize, markdownSchema)
  .use(rehypeMarkMath)
  .use(rehypeHeadingAnchors)
  .use(rehypeCallouts)
  .freeze();

// remark-math is not a dependency here (I owns the manifest). Math fences and
// $...$ spans therefore arrive as ordinary text/code; rehypeMarkMath still
// marks ```math fences (language-math class survives sanitize), and the
// renderer shows the source text until I adds the parser + KaTeX.
export function parseMarkdown(content: string): HastNode {
  return processor.runSync(processor.parse(content));
}

/** Parse with loose dollars escaped so "$5 and $10" stays prose. */
export function parseMarkdownForPreview(source: string): HastNode {
  const needsEscape = mathSyntaxOf(source)?.singleDollar;
  return parseMarkdown(needsEscape ? escapeLooseDollars(source) : source);
}

const assetOrigin = /^(?:asset:|(?:https?:)?\/\/asset\.localhost(?:[/:?#]|$))/i;
const imageData =
  /^data:image\/(?:avif|bmp|gif|jpeg|png|svg\+xml|webp|x-icon|vnd\.microsoft\.icon)[;,]/i;

function webUrl(value: string): string | undefined {
  // Backslashes are treated as separators by the web URL parser.
  const normalized = value.replace(/\\/g, "/");
  if (normalized.startsWith("//")) {
    try {
      return new URL(`https:${normalized}`).href;
    } catch {
      return undefined;
    }
  }
  return /^https?:\/\//i.test(value) ? value : undefined;
}

export function classifyImage(path: string, boundary: string, source: string) {
  const src = source.trim();
  if (assetOrigin.test(src)) return null;
  if (imageData.test(src)) return { kind: "inline", url: src } as const;
  const remote = webUrl(src);
  if (remote) return { kind: "remote", url: remote } as const;
  const absolute = resolveRelativeAsset(path, src);
  if (
    absolute &&
    isAllowedLocalImage(absolute, {
      boundary,
      isReadable: (file) => checkReadable(file).ok,
    })
  ) {
    return { kind: "local", path: absolute } as const;
  }
  return null;
}

export function classifyLink(path: string, source: string) {
  const href = source.trim();
  if (!href || assetOrigin.test(href)) return null;
  const external = webUrl(href);
  if (external || isExternalUrl(href)) {
    return { kind: "external", href: external ?? href } as const;
  }
  const hash = href.indexOf("#");
  const fragment = hash >= 0 ? href.slice(hash + 1) || undefined : undefined;
  const target =
    hash === 0 ? (fragment ? path : null) : resolveRelativeAsset(path, href);
  if (!target) return null;
  const relativeHref = /^(?:#|\.\.?\/)/.test(href) ? href : `./${href}`;
  return { kind: "local", href: relativeHref, path: target, fragment } as const;
}
