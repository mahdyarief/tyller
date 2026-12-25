import { reportError } from "@/app/close";
import { toast } from "@/ui/toast";
import { beforeEach, expect, it, vi } from "vitest";

const shown = vi.spyOn(toast, "error");
beforeEach(() => shown.mockClear());

const words = (error: unknown) => {
  shown.mockClear();
  reportError(error);
  return shown.mock.calls[0]?.[1]?.description;
};

it("says nothing when the tab of the action is gone", () => {
  reportError({ code: "tab_gone", message: "That tab is already closed." });
  reportError(
    Object.assign(new Error("That tab is already closed."), {
      code: "tab_gone",
    }),
  );
  // The desktop's own answer.
  reportError("UnknownTab");
  expect(shown).not.toHaveBeenCalled();
});

it("keeps the error for a tab that is out of reach, and for other things", () => {
  const text = "That tab is in another Space, or this device may not use it.";
  expect(words({ code: "not_found", message: text })).toBe(text);
  expect(words({ code: "not_found", message: "No such space." })).toBe(
    "No such space.",
  );
});

it.each([
  "invalid_request",
  "invalid_topic",
  "unauthenticated",
  "unassigned",
  "forbidden",
  "grant_changed",
  "not_found",
  "stale_revision",
  "confirmation_required",
  "session_superseded",
  "stream_expired",
  "rate_limited",
  "workspace_unavailable",
  "poll_replaced",
  "some_new_code",
])("shows %s as a sentence", (code) => {
  for (const message of [
    "base rev is stale",
    code,
    "",
    'Bad {"a":1}',
    "WrongTabKind",
    undefined,
  ]) {
    const text = words({ code, message, version: 3 });
    expect(text).toMatch(/^[A-Z][^{}_`]*\.$/);
    expect(text).not.toContain("WrongTabKind");
  }
});

it("keeps readable reasons and drops the raw ones", () => {
  expect(words("DirtyEditors")).toContain("unsaved editor tabs");
  expect(words(new Error("path is outside this space"))).toBe(
    "Path is outside this space.",
  );
  expect(words(new TypeError("Failed to fetch (workspace_command)"))).toBe(
    "Tyller is not reachable right now. Try again.",
  );
  expect(
    words('RevisionConflict: stale base; current stamp is {"rev":"2"}'),
  ).toBe("Something else changed first. Try again.");
  expect(words("WrongTabKind")).toBe("That did not work. Try again.");
});
