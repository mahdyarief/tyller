import type { ChatSnapshot_Serialize as Snapshot } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ArrowDown02Icon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, onSettled, Show } from "solid-js";
import type { historySearch } from "./Search";

export function latestMessages(
  log: () => HTMLDivElement | undefined,
  search: ReturnType<typeof historySearch>,
  composer: () => HTMLTextAreaElement | undefined,
) {
  const [away, setAway] = createSignal(false);
  let following = true;
  let destination = 0;
  let lastTop = 0;

  function follow() {
    following = true;
    destination = 0;
    setAway(false);
  }

  function measure() {
    const el = log();
    if (!el?.clientHeight || search.page()) return;
    const end = el.scrollHeight - el.clientHeight;
    const gap = end - el.scrollTop;
    if (destination) {
      // The tail can grow while the browser animates to the old end.
      if (el.scrollTop >= Math.min(destination, end) - 1) {
        follow();
        el.scrollTop = end;
      } else if (el.scrollTop < lastTop) destination = 0;
      lastTop = el.scrollTop;
      if (destination || following) return;
    }
    if (gap <= 32) return follow();
    following = false;
    setAway(true);
  }

  function resize() {
    const el = log();
    if (!el?.clientHeight || search.page()) return;
    if (following) el.scrollTop = el.scrollHeight;
    else measure();
  }

  function received(previous: Snapshot | undefined, next: Snapshot) {
    if (!previous || previous.change.generation !== next.change.generation) {
      follow();
      queueMicrotask(resize);
    }
  }

  function jump(event: MouseEvent) {
    const el = log();
    if (!el) return;
    if (event.detail === 0) composer()?.focus({ preventScroll: true });
    if (search.page()) return search.close();
    const end = el.scrollHeight - el.clientHeight;
    if (end - el.scrollTop <= el.clientHeight * 2 &&
      !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) {
      lastTop = el.scrollTop;
      destination = end;
      el.scrollTo({ top: end, behavior: "smooth" });
    } else {
      follow();
      el.scrollTop = end;
    }
  }

  function Jump() {
    createEffect(() => !!search.page(), (older, wasOlder) => {
      if (older) destination = 0;
      else if (wasOlder) follow();
    });
    onSettled(() => {
      const el = log();
      if (!el) return;
      el.addEventListener("scroll", measure, { passive: true });
      const observer = typeof ResizeObserver !== "undefined" && new ResizeObserver(resize);
      if (observer) {
        observer.observe(el);
        if (el.firstElementChild) observer.observe(el.firstElementChild);
      }
      resize();
      return () => {
        el.removeEventListener("scroll", measure);
        if (observer) observer.disconnect();
      };
    });
    return (
      <Show when={away() || search.page()}>
        <Button variant="outline" size="icon" aria-label="Jump to latest"
          // Half of it lies in the gap below the chat, so that it hides little text.
          class="absolute -bottom-1.5 left-1/2 -translate-x-1/2 rounded-full bg-card dark:bg-card dark:hover:bg-secondary shadow-md pointer-coarse:-bottom-3.5"
          onMouseDown={event => event.preventDefault()} onClick={jump}>
          <Icon icon={ArrowDown02Icon} size={16} aria-hidden="true" />
        </Button>
      </Show>
    );
  }
  // Your own message belongs in view, wherever you were reading.
  function sent() {
    follow();
    resize();
  }
  return { Jump, received, measure, sent };
}
