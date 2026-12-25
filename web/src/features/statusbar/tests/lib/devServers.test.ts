import { describe, expect, it } from "vitest";
import { DevServerUrlScanner, dedupeDevServers, findLoopbackUrls } from "../../lib/devServers";

describe("findLoopbackUrls (row 162)", () => {
  it("finds loopback URLs, maps 0.0.0.0 to localhost", () => {
    expect(findLoopbackUrls("Local: http://localhost:5173/")).toEqual([{ port: 5173, url: "http://localhost:5173/" }]);
    expect(findLoopbackUrls("http://0.0.0.0:3000/app.")).toEqual([{ port: 3000, url: "http://localhost:3000/app" }]);
  });
  it("ignores non-loopback and bad ports", () => {
    expect(findLoopbackUrls("https://example.com:443/")).toEqual([]);
    expect(findLoopbackUrls("http://localhost:99999/")).toEqual([]);
  });
  it("scanner holds split addresses until line end", () => {
    const s = new DevServerUrlScanner();
    expect(s.push(new TextEncoder().encode("Local: http://localhost:5"))).toEqual([]);
    expect(s.push(new TextEncoder().encode("173/\n"))).toEqual([{ port: 5173, url: "http://localhost:5173/" }]);
  });
});

describe("dedupeDevServers", () => {
  it("dedupes by port+host, rejects invalid", () => {
    const out = dedupeDevServers(["http://localhost:5173/", "http://localhost:5173/", "not a url", { port: 5173, url: "http://localhost:5173/", host: "ssh1" }]);
    expect(out).toHaveLength(2);
    expect(out.map((s) => s.host)).toEqual([null, "ssh1"]);
  });
});
