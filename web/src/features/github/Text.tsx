import { parseMarkdown } from "@/features/markdown/markdownContent";
import { renderMarkdown } from "@/features/markdown/renderMarkdown";
import { createEffect } from "solid-js";
import { readable } from "./lib/body";

/** Render GitHub prose without granting access to workspace files. */
export function Text(props: { body: string }) {
  let box!: HTMLDivElement;
  createEffect(
    () => props.body,
    (body) => {
      const controller = new AbortController();
      const { fragment } = renderMarkdown(parseMarkdown(readable(body)), {
        path: "/github.md",
        boundary: "/",
        signal: controller.signal,
      });
      box.replaceChildren(fragment);
      return () => controller.abort();
    },
  );
  return <div ref={box} class="gh-words markdown-body" />;
}
