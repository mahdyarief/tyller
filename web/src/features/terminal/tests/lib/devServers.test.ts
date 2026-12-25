import { describe, expect, it } from "vitest";
import {
  DevServerUrlScanner,
  findLoopbackUrls,
} from "../../lib/devServers";

const bytes = (text: string) => new TextEncoder().encode(text);

describe("findLoopbackUrls", () => {
  it("finds a localhost address with its path", () => {
    expect(findLoopbackUrls("Local:   http://localhost:5173/")).toEqual([
      { port: 5173, url: "http://localhost:5173/" },
    ]);
  });

  it("rewrites 0.0.0.0 and [::] to localhost", () => {
    expect(findLoopbackUrls("http://0.0.0.0:8080/app")).toEqual([
      { port: 8080, url: "http://localhost:8080/app" },
    ]);
    expect(findLoopbackUrls("https://[::1]:8443")).toEqual([
      { port: 8443, url: "https://[::1]:8443/" },
    ]);
  });

  it("ignores non-loopback hosts and bad ports", () => {
    expect(findLoopbackUrls("http://example.com:5173/")).toEqual([]);
    expect(findLoopbackUrls("http://localhost:0/")).toEqual([]);
    expect(findLoopbackUrls("http://localhost:99999/")).toEqual([]);
    expect(findLoopbackUrls("no address here")).toEqual([]);
  });

  it("drops sentence punctuation after the address", () => {
    expect(findLoopbackUrls("see http://127.0.0.1:3000/dev.")).toEqual([
      { port: 3000, url: "http://127.0.0.1:3000/dev" },
    ]);
  });
});

describe("DevServerUrlScanner", () => {
  it("reports an address split across chunks once its line completes", () => {
    const scanner = new DevServerUrlScanner();
    expect(scanner.push(bytes("Local: http://localhost:51"))).toEqual([]);
    expect(scanner.push(bytes("73/\n"))).toEqual([
      { port: 5173, url: "http://localhost:5173/" },
    ]);
  });

  it("strips ANSI escapes inside an address", () => {
    const scanner = new DevServerUrlScanner();
    const out = scanner.push(
      bytes("Local: http://localhost:\x1b[1m5173\x1b[0m/\n"),
    );
    expect(out).toEqual([{ port: 5173, url: "http://localhost:5173/" }]);
  });

  it("returns nothing for output without an address", () => {
    const scanner = new DevServerUrlScanner();
    expect(scanner.push(bytes("just some build output\n"))).toEqual([]);
  });
});
