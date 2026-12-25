import { createEffect, createSignal, untrack } from "solid-js";
import { clampZoom, fitScale, type Size, stepZoom, wheelZoom } from "./zoomPan";

export function useZoomPan(
  natural: () => Size | null,
  resetKey: () => unknown,
  inset: Size,
) {
  const [zoom, setZoom] = createSignal<number | "fit">("fit");
  const [box, setBox] = createSignal<Size>({ width: 0, height: 0 });
  const [viewportEl, setViewportEl] = createSignal<HTMLDivElement | null>(null);
  const [contentEl, setContentEl] = createSignal<HTMLDivElement | null>(null);

  const setViewport = (el: HTMLDivElement | null) => setViewportEl(el);
  const setContent = (el: HTMLDivElement | null) => setContentEl(el);

  // reset on new file
  createEffect(resetKey, () => {
    setZoom("fit");
  });

  // measure viewport
  createEffect(viewportEl, (vp) => {
    if (!vp) return;
    const measure = () => {
      const width = vp.clientWidth - inset.width;
      const height = vp.clientHeight - inset.height;
      setBox((prev) =>
        prev.width === width && prev.height === height
          ? prev
          : { width, height },
      );
    };
    if (typeof ResizeObserver === "undefined") {
      measure();
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(vp);
    measure();
    return () => observer.disconnect();
  });

  const scale = () =>
    zoom() === "fit" ? fitScale(box(), natural()) : (zoom() as number);
  const fitted = () => zoom() === "fit";

  const [scaleVal, setScaleVal] = createSignal(untrack(scale));
  createEffect(scale, (s) => {
    setScaleVal(s);
  });

  const zoomTo = (next: number, at?: { x: number; y: number }) => {
    const content = contentEl();
    const viewport = viewportEl();
    let anchor: { x: number; y: number; relX: number; relY: number } | null =
      null;
    if (content && viewport) {
      const rect = content.getBoundingClientRect();
      const view = viewport.getBoundingClientRect();
      const x = at?.x ?? view.left + view.width / 2;
      const y = at?.y ?? view.top + view.height / 2;
      anchor = {
        x,
        y,
        relX: rect.width ? (x - rect.left) / rect.width : 0.5,
        relY: rect.height ? (y - rect.top) / rect.height : 0.5,
      };
    }
    setZoom(clampZoom(next));
    if (anchor && content && viewport) {
      queueMicrotask(() => {
        const rect = content.getBoundingClientRect();
        viewport.scrollLeft +=
          rect.left + anchor!.relX * rect.width - anchor!.x;
        viewport.scrollTop += rect.top + anchor!.relY * rect.height - anchor!.y;
      });
    }
  };

  const size = () => {
    const n = natural();
    if (!n) return null;
    const s = scale();
    return { width: n.width * s, height: n.height * s };
  };

  // event listeners
  createEffect(viewportEl, (viewport) => {
    if (!viewport) return;
    let pinch: { distance: number; zoom: number } | null = null;
    let drag: { x: number; y: number; left: number; top: number } | null = null;
    const spread = (touches: TouchList) =>
      Math.hypot(
        touches[0].clientX - touches[1].clientX,
        touches[0].clientY - touches[1].clientY,
      );

    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey && !event.metaKey) return;
      event.preventDefault();
      const dy = event.deltaMode === 1 ? event.deltaY * 16 : event.deltaY;
      zoomTo(wheelZoom(scaleVal(), dy), { x: event.clientX, y: event.clientY });
    };
    const onTouchStart = (event: TouchEvent) => {
      if (event.touches.length === 2) {
        pinch = { distance: spread(event.touches), zoom: scaleVal() };
      }
    };
    const onTouchMove = (event: TouchEvent) => {
      if (!pinch || event.touches.length !== 2 || !pinch.distance) return;
      event.preventDefault();
      const a = event.touches[0],
        b = event.touches[1];
      zoomTo((pinch.zoom * spread(event.touches)) / pinch.distance, {
        x: (a.clientX + b.clientX) / 2,
        y: (a.clientY + b.clientY) / 2,
      });
    };
    const onTouchEnd = () => {
      pinch = null;
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.pointerType !== "mouse" || event.button !== 0) return;
      drag = {
        x: event.clientX,
        y: event.clientY,
        left: viewport.scrollLeft,
        top: viewport.scrollTop,
      };
    };
    const onPointerMove = (event: PointerEvent) => {
      if (!drag) return;
      viewport.scrollLeft = drag.left - (event.clientX - drag.x);
      viewport.scrollTop = drag.top - (event.clientY - drag.y);
    };
    const onPointerUp = () => {
      drag = null;
    };

    viewport.addEventListener("wheel", onWheel, { passive: false });
    viewport.addEventListener("touchstart", onTouchStart, { passive: true });
    viewport.addEventListener("touchmove", onTouchMove, { passive: false });
    viewport.addEventListener("touchend", onTouchEnd);
    viewport.addEventListener("touchcancel", onTouchEnd);
    viewport.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    return () => {
      viewport.removeEventListener("wheel", onWheel);
      viewport.removeEventListener("touchstart", onTouchStart);
      viewport.removeEventListener("touchmove", onTouchMove);
      viewport.removeEventListener("touchend", onTouchEnd);
      viewport.removeEventListener("touchcancel", onTouchEnd);
      viewport.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
    };
  });

  return {
    setViewport,
    setContent,
    scale,
    fitted,
    size,
    fit: () => setZoom("fit"),
    actual: () => zoomTo(1),
    zoomIn: () => zoomTo(stepZoom(scaleVal(), 1)),
    zoomOut: () => zoomTo(stepZoom(scaleVal(), -1)),
    toggle: (at: { x: number; y: number }) =>
      zoom() === "fit" ? zoomTo(1, at) : setZoom("fit"),
  };
}
