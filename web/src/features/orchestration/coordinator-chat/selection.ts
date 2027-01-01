// A drag can span several messages. Retry only the affected work when the
// selection moves, without copying text or restoring a stale document range.
export function waitForSelection(
  element: HTMLElement,
  resume: () => void,
  signal?: AbortSignal,
) {
  const selection = document.getSelection();
  if (
    !selection ||
    selection.isCollapsed ||
    !selection.getRangeAt(0).intersectsNode(element)
  )
    return false;
  document.addEventListener("selectionchange", resume, { once: true, signal });
  return true;
}
