export type SurfaceDom = {
  readonly root: HTMLDivElement;
  readonly input: HTMLTextAreaElement;
  readonly scrollbar: HTMLDivElement;
  readonly scrollbarContent: HTMLDivElement;
};

/** The elements of a terminal surface; `renderer` names it for tests and diagnostics. */
export function createSurfaceDom(renderer: "webgpu" | "webgl"): SurfaceDom {
  const input = document.createElement("textarea");
  const root = document.createElement("div");
  const scrollbar = document.createElement("div");
  const scrollbarContent = document.createElement("div");
  root.className = "absolute inset-0 overflow-hidden";
  root.style.userSelect = "none";
  root.setAttribute("data-tyller-ghostty-surface", renderer);
  root.setAttribute("data-tyller-terminal-surface", "");
  input.setAttribute("aria-label", "Terminal input");
  input.setAttribute("autocapitalize", "off");
  input.setAttribute("autocomplete", "off");
  input.setAttribute("spellcheck", "false");
  input.style.cssText =
    "position:absolute;left:0;top:0;width:1px;height:1px;opacity:0;resize:none;pointer-events:none;";
  scrollbar.setAttribute("aria-label", "Terminal scrollback");
  scrollbar.setAttribute("role", "scrollbar");
  scrollbar.style.cssText =
    "position:absolute;inset:0 0 0 auto;z-index:10;width:11px;overflow-x:hidden;overflow-y:scroll;overscroll-behavior:contain;visibility:hidden;";
  scrollbarContent.style.cssText = "width:1px;height:1px;";
  scrollbar.append(scrollbarContent);
  root.append(input, scrollbar);
  return { root, input, scrollbar, scrollbarContent };
}
