import { splitFrontmatter } from "./frontmatter";

const markdownViews = new Map<number, { path: string; mindMap: boolean }>();

export function markdownMindMap(id: number, path: string, source: string) {
  const saved = markdownViews.get(id);
  if (saved?.path === path) return saved.mindMap;
  return (
    /\.mm\.md$/i.test(path) ||
    /^markmap:(?=\s|$)/m.test(splitFrontmatter(source).frontmatter?.raw ?? "")
  );
}

export function rememberMarkdownView(
  id: number,
  path: string,
  mindMap: boolean,
) {
  markdownViews.delete(id);
  markdownViews.set(id, { path, mindMap });
  if (markdownViews.size > 128) {
    const oldest = markdownViews.keys().next();
    if (!oldest.done) markdownViews.delete(oldest.value);
  }
}
