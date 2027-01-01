/**
 * Text that reaches the terminal's field without a usable key press: soft
 * keyboards, input methods, dictation. The field mirrors what was typed since
 * the last Enter or key, and only its difference to what was already sent goes
 * out, so an event reported twice sends nothing twice and a correction of a
 * sent word becomes backspaces and the new text.
 */
export type SoftKeyboardOptions = {
  /**
   * A phone or tablet: the field keeps its text for corrections, and one space
   * before it, since Android sends no delete for an empty field.
   */
  readonly keepText: boolean;
  /** Android composes every word: show it while it is typed. */
  readonly streamComposition: boolean;
  /** A key row modifier waits for the next letter: that one is sent at once. */
  readonly latched: () => boolean;
  readonly onEdit: (backspaces: number, text: string) => void;
  readonly onEnter: () => void;
  readonly onPaste: (text: string) => void;
};

// These compositions are a reading, not the text itself: only the commit counts.
const READING =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}\uff01-\uff5e]/u;
const DEAD_KEY = /^[\p{Sk}~]$/u;
const graphemes = new Intl.Segmenter();

export type SoftKeyboard = {
  /** The line changed by another way: later corrections must not touch it. */
  reset(): void;
  cancel(): void;
};

export function attachSoftKeyboard(
  field: HTMLTextAreaElement,
  options: SoftKeyboardOptions,
): SoftKeyboard {
  const base = options.keepText ? " " : "";
  let sent = "";
  let composing = false;
  // Kept after a commit: a pinyin or romaji reading starts with Latin letters.
  let reading = false;
  let deadKey = false;
  const held = () =>
    composing &&
    (!options.streamComposition ||
      deadKey ||
      (reading && !options.latched()));

  const reset = () => {
    if (held()) return;
    sent = "";
    if (field.value !== base) field.value = base;
    if (base && document.activeElement === field)
      field.setSelectionRange(base.length, base.length);
  };

  const sync = (inputType = "") => {
    if (held()) return;
    const { value } = field;
    const text = value.startsWith(base) ? value.slice(base.length) : value;
    if (inputType === "insertLineBreak" || inputType === "insertParagraph") {
      reset();
      options.onEnter();
      return;
    }
    let same = 0;
    while (same < sent.length && sent[same] === text[same]) same++;
    // Never half a surrogate pair.
    if (/[\ud800-\udbff]/.test(sent[same - 1] ?? "")) same--;
    const removed = sent.slice(same);
    const added = text.slice(same);
    const backspaces =
      base && !value && !sent ? 1 : [...graphemes.segment(removed)].length;
    sent = text;
    const enter = added === "\n";
    const paste =
      inputType === "insertFromPaste" ||
      inputType === "insertFromDrop" ||
      (!enter && added.includes("\n"));
    if (enter || paste) {
      reset();
      if (backspaces) options.onEdit(backspaces, "");
      if (enter) options.onEnter();
      else if (added) options.onPaste(added);
      return;
    }
    if (composing) {
      if (backspaces || added) options.onEdit(backspaces, added);
      return;
    }
    if (!base || !value) reset();
    if (backspaces || added) options.onEdit(backspaces, added);
  };

  let abandoned = false;
  const cancel = () => {
    abandoned ||= composing;
    composing = false;
    reading = false;
    deadKey = false;
    reset();
  };
  field.addEventListener("blur", cancel);
  field.addEventListener("compositionstart", () => {
    abandoned = false;
    composing = true;
    deadKey = false;
  });
  field.addEventListener("compositionupdate", (event) => {
    if (READING.test(event.data)) reading = true;
    deadKey = DEAD_KEY.test(event.data);
  });
  field.addEventListener("compositionend", (event) => {
    composing = false;
    if (abandoned) { reset(); return; }
    if (event.data) reading = READING.test(event.data);
    sync();
  });
  field.addEventListener("input", (event) => {
    const type = (event as InputEvent).inputType;
    if (abandoned && /composition/i.test(type)) { reset(); return; }
    abandoned = false;
    sync(type);
  });
  // A tap can move the caret into the invisible text.
  for (const type of ["pointerdown", "click"])
    field.addEventListener(type, reset);
  reset();
  return { reset, cancel };
}
