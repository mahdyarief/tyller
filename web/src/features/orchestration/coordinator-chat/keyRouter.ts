import type { InputContext } from "./commands";

export function mention(value: string, caret: number) {
  const prefix = value.slice(0, caret);
  const start = prefix.lastIndexOf("@");
  if (start < 0 || (start && !/\s/.test(prefix[start - 1]))) return;
  const query = prefix.slice(start + 1);
  if (/\s/.test(query) || query.length > 256) return;
  const after = value.slice(caret).search(/\s/);
  return { query, start, end: after < 0 ? value.length : caret + after };
}

function onEdge(field: HTMLTextAreaElement, first: boolean) {
  const text = first
    ? field.value.slice(0, field.selectionStart)
    : field.value.slice(field.selectionEnd);
  if (!text) return true;
  if (text.includes("\n")) return false;
  const style = getComputedStyle(field);
  const line = parseFloat(style.lineHeight);
  if (!line || field.scrollHeight <= line) return true;
  // A soft wrap counts as a line too. Measure only for history navigation.
  const probe = document.createElement("div");
  Object.assign(probe.style, {
    position: "fixed",
    visibility: "hidden",
    whiteSpace: "pre-wrap",
    overflowWrap: "break-word",
    font: style.font,
    lineHeight: style.lineHeight,
    letterSpacing: style.letterSpacing,
    width: `${field.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)}px`,
  });
  probe.textContent = text;
  document.body.append(probe);
  const fits = probe.offsetHeight <= Math.ceil(line);
  probe.remove();
  return fits;
}

export function routeKey(
  event: KeyboardEvent,
  field: HTMLTextAreaElement,
  list: (key: string) => boolean,
  recall: InputContext["recall"] | undefined,
  phone: boolean,
  submit: () => void,
) {
  if (event.isComposing || event.keyCode === 229 || event.defaultPrevented)
    return;
  const key = event.key;
  if (key === "Enter" && event.repeat && !event.shiftKey && !phone) {
    event.preventDefault();
    return;
  }
  const plain =
    !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
  if (plain && !field.readOnly && field.selectionStart === field.selectionEnd) {
    if (
      list(key) ||
      (recall &&
        (key === "Escape" ||
          ((key === "ArrowUp" || key === "ArrowDown") &&
            onEdge(field, key === "ArrowUp"))) &&
        recall(key))
    ) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
  }
  if (key !== "Enter" || event.shiftKey || phone) return;
  event.preventDefault();
  if (!event.repeat && !field.readOnly) submit();
}
