import { rememberMermaidView, splitTabs } from "@/features/preview/splitIntent";

type Preview = { tabId: number; path: string; split: boolean };

export function present({ tabId, path, split }: Preview) {
  if (/\.(?:mmd|mermaid)$/i.test(path))
    rememberMermaidView(tabId, path, split ? "split" : "rendered");
  else if (/\.(?:md|markdown)$/i.test(path) && split) splitTabs.add(tabId);
  window.dispatchEvent(
    new CustomEvent<Preview>("tyller:preview-mode", {
      detail: { tabId, path, split },
    }),
  );
}

export function listenPreview(
  tabId: number,
  path: () => string,
  apply: (split: boolean) => void,
) {
  const handle = (event: Event) => {
    const detail = (event as CustomEvent<Preview>).detail;
    if (detail.tabId === tabId && detail.path === path()) apply(detail.split);
  };
  window.addEventListener("tyller:preview-mode", handle);
  return () => window.removeEventListener("tyller:preview-mode", handle);
}
