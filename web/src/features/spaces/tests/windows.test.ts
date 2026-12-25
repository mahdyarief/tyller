import { describe, expect, it } from "vitest";
import {
  describeSpaceHost,
  isHomeWindow,
  isSpaceWindow,
} from "../lib/windows";

describe("spaces windows helpers", () => {
  it("identifies home and space windows", () => {
    expect(isHomeWindow("main")).toBe(true);
    expect(isHomeWindow("space-abc")).toBe(false);
    expect(isSpaceWindow("space-abc")).toBe(true);
    expect(isSpaceWindow("main")).toBe(false);
  });

  it("describes space host", () => {
    expect(describeSpaceHost("main")).toBe("in the host's main window");
    expect(describeSpaceHost("space-abc")).toBe("in a focus window");
  });
});
