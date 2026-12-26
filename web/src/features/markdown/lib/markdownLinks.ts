import { openExternalUrl } from "@/core/externalLink";
import { toast } from "@/ui/toast";
import type { classifyLink } from "../markdownContent";

type Link = NonNullable<ReturnType<typeof classifyLink>>;
type LinkOptions = {
  signal: AbortSignal;
  openFile?: (path: string, pin?: boolean, fragment?: string) => void;
};

export function configureLink(
  anchor: HTMLAnchorElement,
  link: Link,
  options: LinkOptions,
) {
  anchor.setAttribute("href", link.href);
  anchor.rel = "noreferrer";
  const activate = (event: MouseEvent) => activateLink(event, link, options);
  anchor.addEventListener("click", activate);
  anchor.addEventListener("auxclick", activate);
}

export function activateLink(
  event: MouseEvent,
  link: Link,
  options: LinkOptions,
) {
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
}

