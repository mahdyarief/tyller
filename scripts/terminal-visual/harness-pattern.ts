export const PALETTE = [
  [0x1b, 0x1d, 0x1f], [0xe0, 0x55, 0x55], [0x6f, 0xc3, 0x6f], [0xe5, 0xc0, 0x7b],
  [0x61, 0xaf, 0xef], [0xc6, 0x78, 0xdd], [0x56, 0xb6, 0xc2], [0xd0, 0xd4, 0xd9],
  [0x5c, 0x63, 0x70], [0xff, 0x6b, 0x6b], [0x8e, 0xe0, 0x8e], [0xff, 0xdf, 0x8e],
  [0x82, 0xc4, 0xff], [0xe0, 0x9b, 0xf5], [0x7e, 0xdc, 0xe6], [0xff, 0xff, 0xff],
] as const;
export const theme = {
  background: [0x16, 0x18, 0x1b],
  foreground: [0xd0, 0xd4, 0xd9],
  cursor: [0xf0, 0xc0, 0x40],
  cursorText: [0x10, 0x40, 0xd0],
  selection: { color: [0x50, 0x80, 0xc0], alpha: 0.45 },
  palette: PALETTE,
} as const;
export const pack = (color: readonly number[]) => (color[0] << 16) | (color[1] << 8) | color[2];

export function pattern(fontSize: number): string {
  const esc = "\x1b[";
  const lines: string[] = [];
  const colored = (code: string, text: string) => `${esc}${code}m${text}${esc}0m`;
  lines.push(
    `${colored("1;38;5;81", "Tyller renderer harness")}  dpr=${window.devicePixelRatio} font=${fontSize}px`,
  );
  lines.push(" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~");
  lines.push(`regular: The quick brown fox jumps over the lazy dog 0123456789 {}[]()<>`);
  lines.push(`${colored("1", "bold:    The quick brown fox jumps over the lazy dog 0123456789 {}[]()<>")}`);
  lines.push(`${colored("3", "italic:  The quick brown fox jumps over the lazy dog 0123456789 {}[]()<>")}`);
  lines.push(`${colored("1;3", "bold-it: The quick brown fox jumps over the lazy dog 0123456789 {}[]()<>")}`);
  lines.push("┌──┬──┐ ╔══╦══╗ ╭──╮  ├──┼──┤ ║  ║  ║ │  │  │  └──┴──┘ ╚══╩══╝ ╰──╯  ▀▄█▌▐ ░▒▓ ▁▂▃▄▅▆▇█");
  lines.push("│ box ││ box │  ┃ heavy ┃  ┏━━┓  ┗━━┛   ◢◣◤◥  ⣿⣷⣯  ← ↑ → ↓  ✓ ✗ ★ ☆");
  lines.push(
    [
      colored("4", "single"),
      colored("4:2", "double"),
      colored("4:3", "curly"),
      colored("4:4", "dotted"),
      colored("4:5", "dashed"),
      colored("4;58;2;255;90;90", "red-line"),
      colored("4:3;58;2;90;220;120", "green-curly"),
      colored("9", "strike"),
      colored("53", "overline"),
      colored("4;9;53", "all-three"),
    ].join("  "),
  );
  lines.push(
    [
      colored("2", "faint text"),
      colored("5", "blinking"),
      colored("7", "inverse"),
      colored("8", "invisible") + "(<-hidden)",
      colored("1;7", "bold-inv"),
      colored("31;47", "red-on-white"),
      colored("97;44", "white-on-blue"),
      colored("2;4", "faint-underline"),
    ].join("  "),
  );
  let fg = "";
  let bg = "";
  for (let i = 0; i < 8; i += 1) {
    fg += colored(`3${i}`, "ab ") + colored(`9${i}`, "ab ");
    bg += colored(`4${i}`, "  ") + colored(`10${i}`, "  ");
  }
  lines.push(`${fg}${bg}`);
  let strip = "";
  for (let i = 16; i < 52; i += 1) strip += colored(`48;5;${i}`, " ");
  for (let i = 196; i < 232; i += 1) strip += colored(`48;5;${i}`, " ");
  lines.push(strip);
  let ramp = "";
  for (let i = 0; i < 60; i += 1) {
    const v = Math.round((i / 59) * 255);
    ramp += colored(`48;2;${v};${255 - v};${Math.round(v / 2)};38;2;${255 - v};${v};255`, "x");
  }
  lines.push(ramp);
  lines.push("日本語のテキスト 你好，世界 한국어 テスト|ab|日本|cd| wide→" + colored("4:3;58;2;255;200;0", "日本語") + " " + colored("44", "日本") + colored("9", "語") + " " + colored("7", "反転"));
  lines.push("ｆｕｌｌｗｉｄｔｈ ＡＢＣ １２３  ｗ｜ａ｜ｄ  ｜日｜本｜ ｜i｜i｜");
  lines.push("emoji: 😀 🚀 ❤️ 👍🏽 👨‍👩‍👧 🇯🇵 🏳️‍🌈 ✅ ⭐  mixed: a😀b🚀c  " + colored("4", "😀😀") + colored("41", "🚀"));
  lines.push("combining: é ñ ü x̣̃ é̂ Å ǻ  ligature-ish: -> => != <= >= :: === !== ///");
  lines.push("overhang: j g y q p f ℓ ∫ ƒ  ij  AVAWAVA  " + colored("41", "fj") + colored("42", "jf") + colored("44", "ff") + " " + colored("1;3;41", "fff"));
  lines.push("needle in a haystack with needle and another NEEDLE, needle;needle");
  lines.push("selected line one: lorem ipsum dolor sit amet");
  lines.push("selected line two: consectetur adipiscing elit 日本語 end");
  lines.push("selected line three: sed do eiusmod tempor");
  lines.push("rect block A: 0123456789 0123456789 0123456789");
  lines.push("rect block B: abcdefghij abcdefghij abcdefghij");
  lines.push("cursor line> ");
  return lines.join("\r\n");
}

