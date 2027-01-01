// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { attachSoftKeyboard } from "../terminal/softKeyboard";

/**
 * Replays the event sequences recorded in Chrome with phone emulation and
 * input-method events (#538). `\x7f` is a backspace, `<…>` a paste.
 */
const D = "\x7f";

afterEach(() => document.body.replaceChildren());

function harness(over: { keepText?: boolean; stream?: boolean } = {}) {
  const field = document.createElement("textarea");
  document.body.append(field);
  let out = "";
  let latched = false;
  const keyboard = attachSoftKeyboard(field, {
    keepText: over.keepText ?? true,
    streamComposition: over.stream ?? true,
    latched: () => latched,
    onEdit: (backspaces, text) => {
      out += D.repeat(backspaces) + text;
    },
    onEnter: () => {
      out += "\r";
    },
    onPaste: (text) => {
      out += `<${text}>`;
    },
  });
  field.focus();
  const input = (inputType: string) =>
    field.dispatchEvent(new InputEvent("input", { inputType }));
  const composition = (type: string, data: string) =>
    field.dispatchEvent(new CompositionEvent(type, { data }));
  let composed: string | null = null;
  const splice = (removed: number, text: string) => {
    const end = field.selectionStart;
    field.setRangeText(text, end - removed, end, "end");
  };
  const compose = (text: string) => {
    if (composed === null) composition("compositionstart", "");
    composition("compositionupdate", text);
    splice(composed?.length ?? 0, text);
    composed = text;
    input("insertCompositionText");
  };
  return {
    field,
    keyboard,
    input,
    out: () => out,
    latch: () => {
      latched = true;
    },
    compose,
    word: (text: string) => {
      for (let i = 1; i <= text.length; i++) compose(text.slice(0, i));
    },
    commit: (text: string) => {
      if (composed !== null) {
        compose(text);
        composed = null;
        composition("compositionend", text);
        return;
      }
      splice(0, text);
      input("insertText");
    },
    recompose: (text: string) => {
      const at = field.value.lastIndexOf(text);
      field.setSelectionRange(at + text.length, at + text.length);
      composed = text;
      composition("compositionstart", text);
    },
    remove: () => {
      const last = [...new Intl.Segmenter().segment(field.value)].pop();
      splice(last?.segment.length ?? 0, "");
      input("deleteContentBackward");
    },
    enter: () => {
      splice(0, "\n");
      input("insertLineBreak");
    },
  };
}

describe("soft keyboard text", () => {
  it("shows a word while it is composed and sends it once", () => {
    const k = harness();
    k.word("ls");
    expect(k.out()).toBe("ls");
    k.commit("ls");
    k.input("insertText");
    k.commit(" ");
    expect(k.out()).toBe("ls ");
  });

  it("corrects a word on commit", () => {
    const k = harness();
    k.word("teh");
    k.commit("the");
    expect(k.out()).toBe(`teh${D}${D}he`);
  });

  it("replaces a word that was already sent", () => {
    const k = harness();
    k.commit("helo ");
    k.recompose("helo");
    k.commit("hello");
    expect(k.out()).toBe(`helo ${D}${D}lo `);
  });

  it("sends Enter and starts a new line", () => {
    const k = harness();
    k.word("ls");
    k.commit("ls");
    k.enter();
    expect(k.out()).toBe("ls\r");
    expect(k.field.value).toBe(" ");
  });

  it("sends a delete for an empty field, each time", () => {
    const k = harness();
    for (let i = 0; i < 3; i++) k.remove();
    expect(k.out()).toBe(D.repeat(3));
    k.commit("a");
    expect(k.out()).toBe(`${D.repeat(3)}a`);
  });

  it("deletes an emoji with one backspace and never splits one", () => {
    const k = harness();
    k.commit("👍🏽");
    k.remove();
    k.commit("😀");
    k.recompose("😀");
    k.commit("😁");
    expect(k.out()).toBe(`👍🏽${D}😀${D}😁`);
  });

  it("waits for the commit of a dead key", () => {
    const k = harness();
    k.compose("´");
    expect(k.out()).toBe("");
    k.commit("é");
    expect(k.out()).toBe("é");
  });

  it("sends only the committed Japanese text", () => {
    const k = harness();
    k.compose("に");
    k.compose("日本");
    expect(k.out()).toBe("");
    k.commit("日本");
    // The next reading starts with a Latin letter.
    k.compose("k");
    k.compose("き");
    k.commit("木");
    expect(k.out()).toBe("日本木");
    k.latch();
    k.compose("c");
    expect(k.out()).toBe("日本木c");
  });

  it("sends only committed text where compositions are not streamed", () => {
    const k = harness({ keepText: false, stream: false });
    k.word("nihao");
    k.keyboard.reset();
    expect(k.field.value).toBe("nihao");
    k.commit("你好");
    expect(k.out()).toBe("你好");
    expect(k.field.value).toBe("");
  });

  it("drops the abandoned composition and its final input on blur", () => {
    const k = harness({keepText:false, stream:false});
    k.compose("ni");
    k.field.blur();
    k.field.value = "你";
    k.field.dispatchEvent(new CompositionEvent("compositionend", {data:"你"}));
    k.field.value = "你";
    k.input("insertFromComposition");
    expect(k.out()).toBe("");
    k.field.focus();
    k.field.value = "z";
    k.input("insertText");
    expect(k.out()).toBe("z");
  });

  it("pastes several lines and pasted text", () => {
    const k = harness();
    k.commit("one\ntwo");
    k.field.setRangeText("x", 1, 1, "end");
    k.input("insertFromPaste");
    expect(k.out()).toBe("<one\ntwo><x>");
    expect(k.field.value).toBe(" ");
  });

  it("forgets the text once the line changed by another way", () => {
    const k = harness();
    k.commit("ls");
    k.keyboard.reset();
    expect(k.field.value).toBe(" ");
    k.commit("x");
    expect(k.out()).toBe("lsx");
  });
});
