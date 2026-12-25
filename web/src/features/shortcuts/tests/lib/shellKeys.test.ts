import { describe, expect, it } from "vitest";
import {
  isShellKeyShortcut,
  isTheShellsOwnChord,
} from "../../lib/shellKeys";

const chord = (over: Partial<KeyboardEvent> = {}) =>
  ({
    key: "p",
    ctrlKey: true,
    shiftKey: false,
    altKey: false,
    metaKey: false,
    ...over,
  }) as KeyboardEvent;

describe("shellKeys", () => {
  it("names only the history shortcuts as shell keys", () => {
    expect(isShellKeyShortcut("terminal.historyPrev")).toBe(true);
    expect(isShellKeyShortcut("terminal.historyNext")).toBe(true);
    expect(isShellKeyShortcut("terminal.clear")).toBe(false);
    expect(isShellKeyShortcut("commandPalette.files")).toBe(false);
  });

  it("recognizes the shell's own chord for each history shortcut", () => {
    expect(isTheShellsOwnChord("terminal.historyPrev", chord())).toBe(true);
    expect(
      isTheShellsOwnChord("terminal.historyNext", chord({ key: "n" })),
    ).toBe(true);
    expect(isTheShellsOwnChord("terminal.historyPrev", chord({ key: "P" }))).toBe(
      true,
    );
  });

  it("does not treat modified or other chords as the shell's own", () => {
    expect(
      isTheShellsOwnChord(
        "terminal.historyPrev",
        chord({ shiftKey: true }),
      ),
    ).toBe(false);
    expect(
      isTheShellsOwnChord("terminal.historyPrev", chord({ key: "n" })),
    ).toBe(false);
    expect(
      isTheShellsOwnChord(
        "terminal.historyPrev",
        chord({ ctrlKey: false }),
      ),
    ).toBe(false);
    expect(
      isTheShellsOwnChord(
        "terminal.historyPrev",
        chord({ altKey: true }),
      ),
    ).toBe(false);
  });
});
