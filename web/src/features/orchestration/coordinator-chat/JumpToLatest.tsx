import type { ChatSnapshot_Serialize as Snapshot } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ArrowUp02Icon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, onSettled, Show } from "solid-js";
import type { historySearch } from "./Search";
import { waitForSelection } from "./selection";

export function latestMessages(
  log: () => HTMLDivElement | undefined,
  search: ReturnType<typeof historySearch>,
  composer: () => HTMLTextAreaElement | undefined,
) {
  // Negative above the viewport, positive below it, zero while in view.
  const [away, setAway] = createSignal(0);
  let following = true;
  let destination = 0;
  let lastTop = 0;

  // The scrollport is the offset parent. Keep space for actions below
  // the last bubble without following questions past the message.
  function target(el: HTMLElement) {
    const messages = el.querySelectorAll<HTMLElement>(
      "article > [data-message]",
    );
    const message = messages[messages.length - 1];
    const bottom = message
      ? message.offsetTop + message.offsetHeight
      : el.scrollHeight;
    const end = Math.max(
      0,
      Math.min(el.scrollHeight, bottom + el.clientHeight / 3) - el.clientHeight,
    );
    return { bottom, end };
  }

  function follow() {
    following = true;
    destination = 0;
    setAway(0);
  }

  function measure() {
    const el = log();
    if (!el?.clientHeight || search.page()) return;
    const { bottom, end } = target(el);
    if (destination) {
      // The tail can grow while the browser animates to the old end.
      if (el.scrollTop >= Math.min(destination, end) - 1) {
        follow();
        el.scrollTop = end;
      } else if (el.scrollTop < lastTop) destination = 0;
      lastTop = el.scrollTop;
      if (destination || following) return;
    }
    if (Math.abs(end - el.scrollTop) <= 32) return follow();
    following = false;
    const gap = bottom - el.scrollTop;
    setAway(gap < 32 ? -1 : Number(gap > el.clientHeight));
  }

  function resize() {
    const el = log();
    if (!el?.clientHeight || search.page()) return;
    if (waitForSelection(el, resize)) return;
    if (following && !el.querySelector(":focus")) {
      el.scrollTop = target(el).end;
    } else measure();
  }

  function received(previous: Snapshot | undefined, next: Snapshot) {
    if (!previous || previous.change.generation !== next.change.generation) {
      follow();
      queueMicrotask(resize);
    }
  }

  function jump(event?: MouseEvent) {
    const el = log();
    if (!el) return;
    if (event?.detail === 0) composer()?.focus({ preventScroll: true });
    if (search.page()) return search.close();
    // Only explicit navigation and sending may move the outer chat.
    el.scrollIntoView?.({ block: "end" });
    const { end } = target(el);
    if (
      event &&
      end > el.scrollTop &&
      end - el.scrollTop <= el.clientHeight * 2 &&
      !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
    ) {
      lastTop = el.scrollTop;
      destination = end;
      el.scrollTo({ top: end, behavior: "smooth" });
    } else {
      follow();
      el.scrollTop = end;
    }
  }

  function Jump() {
    createEffect(
      () => !!search.page(),
      (older, wasOlder) => {
        if (older) destination = 0;
        else if (wasOlder) queueMicrotask(jump);
      },
    );
    onSettled(() => {
      const el = log();
      if (!el) return;
      el.addEventListener("scroll", measure, { passive: true });
      const observer =
        typeof ResizeObserver !== "undefined" && new ResizeObserver(resize);
      if (observer) {
        observer.observe(el);
        if (el.firstElementChild) observer.observe(el.firstElementChild);
      }
      resize();
      return () => {
        el.removeEventListener("scroll", measure);
        document.removeEventListener("selectionchange", resize);
        if (observer) observer.disconnect();
      };
    });
    return (
      <Show when={away() !== 0 || search.page()}>
        <Button
          variant="outline"
          size="icon"
          aria-label="Jump to latest"
          class="rounded-full bg-card dark:bg-card dark:hover:bg-secondary shadow-md"
          onMouseDown={(event) => event.preventDefault()}
          onClick={jump}
        >
          <Icon
            class={away() < 0 && !search.page() ? "" : "rotate-180"}
            icon={ArrowUp02Icon}
            size={16}
            aria-hidden="true"
          />
        </Button>
      </Show>
    );
  }
  return { Jump, received, measure, sent: jump };
}
