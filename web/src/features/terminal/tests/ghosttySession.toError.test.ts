import { toError } from "@/features/terminal/ghostty/ghosttySession";
import { describe, expect, it } from "vitest";

describe("toError", () => {
  it("uses an IPC error object's message", () => {
    expect(toError({ code: "forbidden", message: "path outside space root" }).message).toBe(
      "path outside space root",
    );
    expect(toError({ code: 42 }).message).toBe(JSON.stringify({ code: 42 }));
    expect(toError("boom").message).toBe("boom");
    expect(toError(new Error("x")).message).toBe("x");
    expect(toError(null).message).toBe("null");
  });
});
