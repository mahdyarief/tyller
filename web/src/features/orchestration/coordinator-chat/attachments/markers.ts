export const marker = (number: number) => `[Image #${number}]`;
const pattern = /(\[Image #[1-4]\])/g;

export function parts(text: string, count: number) {
  return text.split(pattern).map((word, i) => {
    const n = i % 2 && Number(word[8]);
    return n && n <= count ? n : word;
  });
}

export function without(
  text: string,
  count: number,
  removed = 0,
  shift = true,
) {
  return text.replace(
    /( ?)\[Image #([1-4])\]( ?)/g,
    (word, lead, digit, gap, at) => {
      const n = Number(digit);
      if (n > count || n < removed) return word;
      if (!removed || n === removed)
        return at && at + word.length < text.length && !/\s/.test(text[at - 1])
          ? lead || gap
          : "";
      return shift ? lead + marker(n - 1) + gap : word;
    },
  );
}

/** Puts text at a range with one space on each side, ready to type on. */
export function place(
  input: HTMLTextAreaElement,
  text: string,
  start = input.selectionStart,
  end = input.selectionEnd,
) {
  const lead = start && /\S/.test(input.value[start - 1]) ? " " : "";
  const spaced = input.value[end] === " ";
  input.setRangeText(lead + text + (spaced ? "" : " "), start, end, "end");
  if (spaced) input.selectionStart = input.selectionEnd += 1;
  input.focus({ preventScroll: true });
}

export function insert(
  input: HTMLTextAreaElement,
  first: number,
  last: number,
) {
  const all = [];
  for (let i = first; i <= last; i++) all.push(marker(i));
  place(input, all.join(" "));
}

export function erase(
  input: HTMLTextAreaElement,
  count: number,
  back: boolean,
) {
  if (!count || input.readOnly || input.selectionStart !== input.selectionEnd)
    return;
  const start = input.selectionStart - (back ? 10 : 0);
  const word = input.value.slice(start, start + 10);
  if (start < 0 || typeof parts(word, count)[1] !== "number") return;
  input.setSelectionRange(start, start + 10);
  // Leave the edit in the browser's textarea undo history.
  if (!document.execCommand?.("delete"))
    input.setRangeText("", start, start + 10, "end");
  return true;
}
