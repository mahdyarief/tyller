import { movesFocus } from "@/core/useNarrowViewport";
import { TooltipText, tooltipSurface } from "@/ui/tooltip-surface";
import { Positioner, Root } from "@kobalte/core/popper";
import { render } from "@solidjs/web";

const skip =
  ".cm-editor, [contenteditable=true], [data-terminal-area], [data-tyller-terminal-surface], [data-terminal-backend], [data-terminal-drop-leaf], iframe, .markdown-body, [data-preview], [data-slot=tooltip-content]";

function target(node: EventTarget | null) {
  if (!(node instanceof Element)) return;
  const anchor = node.closest("[title]");
  if (anchor instanceof HTMLElement && !node.closest(skip)) return anchor;
}

function redundant(el: HTMLElement, title: string) {
  const text = title.trim();
  if (el.textContent?.trim() !== text) return false;
  const clipped = (node: HTMLElement) =>
    node.scrollWidth > node.clientWidth ||
    node.scrollHeight > node.clientHeight;
  if (clipped(el)) return false;
  for (const child of el.querySelectorAll<HTMLElement>(
    ".truncate, [class*=line-clamp]",
  )) {
    if (child.textContent?.trim() === text && clipped(child)) return false;
  }
  return true;
}

function popup(anchor: HTMLElement, text: string) {
  const mount = document.createElement("div");
  mount.style.pointerEvents = "none";
  (anchor.closest("dialog[open]") ?? document.body).append(mount);
  let content!: HTMLDivElement;
  const dispose = render(
    () => (
      <Root
        anchorRef={() => anchor}
        contentRef={() => content}
        placement={anchor.dataset.titleSide === "right" ? "right" : "top"}
        gutter={7}
        fitViewport
        overflowPadding={8}
      >
        <Positioner class="pointer-events-none">
          <div
            ref={content}
            class={tooltipSurface}
            role="tooltip"
            data-slot="tooltip-content"
          >
            <TooltipText text={text} />
          </div>
        </Positioner>
      </Root>
    ),
    mount,
  );
  return () => {
    dispose();
    mount.remove();
  };
}

export function installTitleHost(first?: Event, keyboard = true) {
  const controller = new AbortController();
  const options = { capture: true, signal: controller.signal };
  let active: HTMLElement | undefined;
  let close: (() => void) | undefined;
  let warmUntil = 0;
  function dismiss() {
    close?.();
    close = undefined;
    active = undefined;
  }

  function start(el: HTMLElement) {
    if (el === active) return;
    dismiss();
    let text = el.getAttribute("title");
    if (!text?.trim()) return;
    active = el;
    let hide: (() => void) | undefined;
    let ready = false;
    let temporary: string | undefined;
    const observer = new MutationObserver((records) => {
      if (!el.isConnected) return dismiss();
      if (!records.some((r) => r.type === "attributes")) return;
      const next = el.getAttribute("title");
      restoreName();
      text = next;
      if (!next?.trim()) return dismiss();
      suppress(next);
      if (ready) show();
    });

    function restoreName() {
      if (temporary && el.getAttribute(temporary) === text)
        el.removeAttribute(temporary);
      temporary = undefined;
    }

    function suppress(value: string) {
      const named =
        el.hasAttribute("aria-label") ||
        el.hasAttribute("aria-labelledby") ||
        el.textContent?.trim() ||
        el.matches("img[alt], input[type=submit], input[type=reset]") ||
        el.querySelector("img[alt], [aria-label]:not([aria-hidden=true])") ||
        ("labels" in el && (el as HTMLInputElement).labels?.length);
      const attribute = named ? "aria-description" : "aria-label";
      if (
        !el.hasAttribute(attribute) &&
        (!named || !el.hasAttribute("aria-describedby"))
      ) {
        temporary = attribute;
        el.setAttribute(attribute, value);
      }
      // An empty title also blocks inherited titles. Ignore our own write.
      el.setAttribute("title", "");
      observer.takeRecords();
    }

    function show() {
      ready = true;
      hide?.();
      hide = undefined;
      if (!el.isConnected) return dismiss();
      if (text && !redundant(el, text)) hide = popup(el, text);
    }

    suppress(text);
    observer.observe(el, { attributes: true, attributeFilter: ["title"] });
    for (let parent = el.parentNode; parent; parent = parent.parentNode)
      observer.observe(parent, { childList: true });
    const timer = setTimeout(show, performance.now() < warmUntil ? 30 : 400);
    close = () => {
      clearTimeout(timer);
      const changed = observer
        .takeRecords()
        .some((r) => r.type === "attributes");
      observer.disconnect();
      restoreName();
      if (!changed && text && el.getAttribute("title") === "")
        el.setAttribute("title", text);
      if (hide) warmUntil = performance.now() + 500;
      hide?.();
    };
  }

  function enter(event: Event) {
    if (event.type === "pointerover") {
      const pointer = event as PointerEvent;
      // A phone also sends a mouse event for the finger once the page moves.
      if (pointer.pointerType === "touch" || pointer.buttons || !movesFocus("")) {
        keyboard = false;
        return dismiss();
      }
    } else if (!keyboard) return;
    const el = target(event.target);
    if (el) start(el);
    else dismiss();
  }
  function leave(event: PointerEvent | FocusEvent) {
    if (active && target(event.relatedTarget) !== active) dismiss();
  }
  document.addEventListener("pointerover", enter, options);
  document.addEventListener("pointerout", leave, options);
  document.addEventListener("focusin", enter, options);
  document.addEventListener("focusout", leave, options);
  function press() {
    keyboard = false;
    dismiss();
  }
  document.addEventListener("pointerdown", press, options);
  document.addEventListener("touchstart", press, { ...options, passive: true });
  document.addEventListener(
    "keydown",
    (event) => {
      keyboard = movesFocus(event.key);
      if (["Escape", "Enter", " "].includes(event.key)) dismiss();
    },
    options,
  );
  for (const type of ["dragstart", "pointercancel"])
    document.addEventListener(type, dismiss, options);
  window.addEventListener("scroll", dismiss, options);
  window.addEventListener("blur", dismiss, { signal: controller.signal });
  if (
    first?.target instanceof Element &&
    first.target.matches(":hover, :focus")
  )
    enter(first);
  return () => {
    controller.abort();
    dismiss();
  };
}
