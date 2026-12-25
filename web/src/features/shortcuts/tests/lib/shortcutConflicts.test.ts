import { describe, expect, it } from "vitest";
import { SHORTCUTS } from "../../shortcutCatalog";
import type { KeyBinding, ShortcutId } from "../../shortcutTypes";
import { shortcutNotes } from "../../lib/shortcutConflicts";

const withUser = (user: Partial<Record<ShortcutId, KeyBinding[]>>) =>
  shortcutNotes(SHORTCUTS, user);

describe("shortcutNotes", () => {
  it("is silent when nothing is overridden", () => {
    expect(withUser({})).toEqual({});
  });

  it("notes a user-bound plain Ctrl+letter as a terminal key", () => {
    // History moved off Ctrl+P: Go to file owns it, and terminals read it.
    const notes = withUser({
      "commandPalette.files": [{ ctrl: true, key: "p" }],
      "terminal.historyPrev": [{ ctrl: true, shift: true, key: "F9" }],
    });
    expect(notes["terminal.historyPrev"]).toBeUndefined();
    expect(notes["commandPalette.files"]).toMatch(/also a terminal key/);
  });

  it("names the shell-key owner when history still holds the chord", () => {
    const notes = withUser({
      "commandPalette.files": [{ ctrl: true, key: "p" }],
      "terminal.historyPrev": [{ ctrl: true, key: "p" }],
    });
    expect(notes["terminal.historyPrev"]).toContain("Go to file");
    expect(notes["commandPalette.files"]).toContain(
      "Previous command in shell history",
    );
  });

  it("does not note the shell keys' own ctrl bytes", () => {
    const user: Partial<Record<ShortcutId, KeyBinding[]>> = {
      "terminal.historyPrev": [{ ctrl: true, key: "p" }],
    };
    expect(withUser(user)["terminal.historyPrev"]).toBeUndefined();
  });

  it("names the owner when a recorded chord is shared", () => {
    const user: Partial<Record<ShortcutId, KeyBinding[]>> = {
      "commandPalette.files": [{ ctrl: true, key: "p" }],
      "tab.new": [{ ctrl: true, key: "p" }],
    };
    const notes = withUser(user);
    expect(notes["commandPalette.files"]).toContain("New tab");
    expect(notes["tab.new"]).toContain("Go to file");
  });

  it("clears the note when the conflicting binding is removed", () => {
    // Ctrl+O unshared: no owner conflict. The control-byte note applies
    // (React parity: a recorded plain Ctrl+letter outside the editor).
    const user: Partial<Record<ShortcutId, KeyBinding[]>> = {
      "commandPalette.files": [{ ctrl: true, key: "o" }],
      "terminal.historyPrev": [{ ctrl: true, shift: true, key: "F9" }],
    };
    const notes = withUser(user);
    expect(notes["terminal.historyPrev"]).toBeUndefined();
    expect(notes["commandPalette.files"]).toMatch(/also a terminal key/);
    // History back on its own chord: silent again.
    expect(
      withUser({ "terminal.historyPrev": [{ ctrl: true, key: "p" }] })[
        "terminal.historyPrev"
      ],
    ).toBeUndefined();
  });
});
