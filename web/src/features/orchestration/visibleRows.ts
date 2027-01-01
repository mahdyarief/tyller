/** Only acknowledge a row with a measurable intersection, including in
 * webviews without IntersectionObserver. Zero-size and detached rows wait. */
function inView(row: Element) {
  if (!row.isConnected || row.closest(".hidden, [hidden], [inert]"))
    return false;
  const rect = row.getBoundingClientRect();
  let left = Math.max(0, rect.left);
  let top = Math.max(0, rect.top);
  let right = Math.min(innerWidth, rect.right);
  let bottom = Math.min(innerHeight, rect.bottom);
  for (let node: Element | null = row; node; node = node.parentElement) {
    if (right <= left || bottom <= top) return false;
    const style = getComputedStyle(node);
    if (
      style.display === "none" ||
      style.visibility === "hidden" ||
      style.opacity === "0"
    )
      return false;
    if (node === row) continue;
    const clipX =
      (style.overflowX || style.overflow || "visible") !== "visible";
    const clipY =
      (style.overflowY || style.overflow || "visible") !== "visible";
    if (!clipX && !clipY) continue;
    const box = node.getBoundingClientRect();
    if (clipX) {
      left = Math.max(left, box.left);
      right = Math.min(right, box.right);
    }
    if (clipY) {
      top = Math.max(top, box.top);
      bottom = Math.min(bottom, box.bottom);
    }
  }
  return (
    (right - left) * (bottom - top) >= rect.width * rect.height * 0.01 &&
    right > left &&
    bottom > top
  );
}

export function observeRows(
  rows: Element[],
  publish: (visible: Element[]) => void,
) {
  let active = true;
  if (typeof IntersectionObserver !== "undefined") {
    const seen = new Set<Element>();
    const observer = new IntersectionObserver(
      (entries) => {
        if (!active) return;
        for (const entry of entries) {
          if (entry.isIntersecting && entry.intersectionRatio >= 0.01)
            seen.add(entry.target);
          else seen.delete(entry.target);
        }
        publish([...seen]);
      },
      { threshold: 0.01 },
    );
    for (const row of rows) observer.observe(row);
    return () => {
      active = false;
      observer.disconnect();
    };
  }
  const measure = () => {
    if (active) publish(rows.filter(inView));
  };
  const resize =
    typeof ResizeObserver === "undefined"
      ? undefined
      : new ResizeObserver(measure);
  for (const row of rows) resize?.observe(row);
  window.addEventListener("scroll", measure, true);
  window.addEventListener("resize", measure);
  measure();
  return () => {
    active = false;
    resize?.disconnect();
    window.removeEventListener("scroll", measure, true);
    window.removeEventListener("resize", measure);
  };
}
