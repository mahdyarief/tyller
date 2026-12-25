import { readFileSync } from "node:fs";
import { afterEach, expect, it, vi } from "vitest";

const boot = readFileSync("public/theme-boot.js", "utf8");

afterEach(() => {
  vi.unstubAllGlobals();
  document.head.innerHTML = "";
});

function viewport(userAgent: string, platform: string, maxTouchPoints: number) {
  document.head.innerHTML =
    '<meta name="viewport" content="width=device-width, initial-scale=1" />';
  vi.stubGlobal("navigator", { userAgent, platform, maxTouchPoints });
  new Function(boot)();
  return document.querySelector<HTMLMetaElement>('meta[name="viewport"]')
    ?.content;
}

it("sets a largest scale on iPhone and iPad only, so focus does not zoom", () => {
  const limited = "width=device-width, initial-scale=1, maximum-scale=1";
  const free = "width=device-width, initial-scale=1";
  expect(viewport("Mozilla/5.0 (iPhone; CPU)", "iPhone", 5)).toBe(limited);
  expect(viewport("Mozilla/5.0 (Macintosh)", "MacIntel", 5)).toBe(limited);
  expect(viewport("Mozilla/5.0 (Macintosh)", "MacIntel", 0)).toBe(free);
  expect(viewport("Mozilla/5.0 (Linux; Android 16)", "Linux armv8l", 5)).toBe(
    free,
  );
});

it("runs in every page that has fields", () => {
  for (const page of ["index", "web-index", "settings"])
    expect(readFileSync(`web/${page}.html`, "utf8")).toMatch(
      /name="viewport"[\s\S]*src="\/theme-boot\.js"/,
    );
});
