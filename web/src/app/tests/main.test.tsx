import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Startup regression (brief §1): main must boot then reconcile, and must
// never blanket-close PTYs at startup. Mount stays blocked on failure
// because start() awaits both before render().
describe("app startup (main.tsx)", () => {
  const source = readFileSync("web/src/app/main.tsx", "utf8");

  it("does not call ptyCloseAll at startup", () => {
    expect(source).not.toContain("ptyCloseAll");
    expect(source).not.toContain("pty_close_all");
  });

  it("boots the workspace then reconciles before render", () => {
    const boot = source.indexOf("workspaceBoot()");
    const reconcile = source.indexOf("ptyReconcile()");
    const renderAt = source.indexOf("render(");
    expect(boot).toBeGreaterThan(-1);
    expect(reconcile).toBeGreaterThan(boot);
    expect(renderAt).toBeGreaterThan(reconcile);
  });
});
