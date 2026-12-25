import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import {
  clearDiagnostics,
  diagnosticsByPath,
  publishDiagnostics,
  readDiagnostics,
  type DiagnosticItem,
  type DiagnosticsScope,
} from "../lib/diagnosticsStore";

const MAX_PAGE_BYTES = 24 * 1024;
const encoder = new TextEncoder();

function bytesOf(value: unknown): number {
  return encoder.encode(JSON.stringify(value)).length;
}

function scope(host: string, spaceId: string, tabId: number): DiagnosticsScope {
  return { host, spaceId, tabId };
}

function item(line: number, message: string): DiagnosticItem {
  return { severity: "error", message, line, column: line + 1 };
}

describe("scoped diagnostics", () => {
  it("publishes and reads with monotonic revisions", () => {
    const s = scope("h-rev", "space-rev", 1);
    const path = "src/rev.ts";
    publishDiagnostics(path, [item(1, "first")], s);
    expect(readDiagnostics(s, path)).toMatchObject({
      status: "ok",
      revision: 1,
      items: [item(1, "first")],
    });

    publishDiagnostics(path, [item(1, "second")], s);
    const current = readDiagnostics(s, path);
    expect(current.revision).toBe(2);
    expect(current.items[0].message).toBe("second");

    const stale = readDiagnostics(s, path, 0, 1);
    expect(stale).toMatchObject({ status: "stale", revision: 2, items: [] });
    expect(readDiagnostics(s, path, 0, 2).status).toBe("ok");

    clearDiagnostics(path, s);
    publishDiagnostics(path, [item(1, "third")], s);
    expect(readDiagnostics(s, path).revision).toBe(3);
  });

  it("distinguishes analyzed zero items from not analyzed", () => {
    const s = scope("h-zero", "space-zero", 7);
    const path = "src/zero.ts";
    expect(readDiagnostics(s, path).status).toBe("not_analyzed");

    publishDiagnostics(path, [], s);
    expect(readDiagnostics(s, path)).toEqual({
      status: "ok",
      revision: expect.any(Number),
      items: [],
    });
    flush();
    expect(path in diagnosticsByPath()).toBe(false);

    clearDiagnostics(path, s);
    expect(readDiagnostics(s, path).status).toBe("not_analyzed");
  });

  it("keeps two scopes isolated and cleans up", () => {
    const a = scope("host-a", "space-1", 1);
    const b = scope("host-b", "space-1", 1);
    const c = scope("host-a", "space-1", 2);
    const path = "src/shared.ts";

    publishDiagnostics(path, [item(1, "from a")], a);
    publishDiagnostics(path, [item(2, "from b")], b);
    publishDiagnostics(path, [item(3, "from c")], c);

    expect(readDiagnostics(a, path).items[0].message).toBe("from a");
    expect(readDiagnostics(b, path).items[0].message).toBe("from b");
    expect(readDiagnostics(c, path).items[0].message).toBe("from c");

    clearDiagnostics(path, a);
    expect(readDiagnostics(a, path).status).toBe("not_analyzed");
    expect(readDiagnostics(b, path).items[0].message).toBe("from b");
    expect(readDiagnostics(c, path).items[0].message).toBe("from c");

    clearDiagnostics(path);
    expect(readDiagnostics(b, path).status).toBe("not_analyzed");
    expect(readDiagnostics(c, path).status).toBe("not_analyzed");
  });

  it("pages 5000 Unicode items without loss under 24KiB", () => {
    const s = scope("h-page", "space-page", 3);
    const path = "src/unicode.ts";
    const items: DiagnosticItem[] = [];
    for (let i = 0; i < 5000; i++) {
      items.push(item(i + 1, `🚀 漢字 café "quote" \\ slash\ttab ${i}`));
    }
    publishDiagnostics(path, items, s);
    const revision = readDiagnostics(s, path).revision;

    const collected: DiagnosticItem[] = [];
    let offset = 0;
    let pages = 0;
    while (true) {
      const page = readDiagnostics(s, path, offset, revision);
      expect(page.status).toBe("ok");
      expect(bytesOf(page)).toBeLessThanOrEqual(MAX_PAGE_BYTES);
      expect(page.items.length).toBeGreaterThan(0);
      collected.push(...page.items);
      pages++;
      if (page.nextOffset === undefined) break;
      expect(page.nextOffset).toBe(offset + page.items.length);
      offset = page.nextOffset;
    }

    expect(pages).toBeGreaterThan(1);
    expect(collected).toEqual(items);
    expect(readDiagnostics(s, path, collected.length).items).toEqual([]);
  });

  it("truncates a long message on its own page without losing items", () => {
    const s = scope("h-trunc", "space-trunc", 4);
    const path = "src/huge.ts";
    const huge = '🚀漢字"\\'.repeat(40_000);
    publishDiagnostics(path, [item(1, "small"), item(2, huge)], s);
    const revision = readDiagnostics(s, path).revision;

    const first = readDiagnostics(s, path, 0, revision);
    expect(bytesOf(first)).toBeLessThanOrEqual(MAX_PAGE_BYTES);
    expect(first.items).toEqual([item(1, "small")]);
    expect(first.nextOffset).toBe(1);

    const second = readDiagnostics(s, path, first.nextOffset!, revision);
    expect(bytesOf(second)).toBeLessThanOrEqual(MAX_PAGE_BYTES);
    expect(second.nextOffset).toBeUndefined();
    expect(second.items).toHaveLength(1);
    const truncated = second.items[0];
    expect(truncated.line).toBe(2);
    expect(truncated.message.length).toBeGreaterThan(0);
    expect(truncated.message.length).toBeLessThan(huge.length);
    expect(huge.startsWith(truncated.message)).toBe(true);
  });

  it("truncates an oversized first item and keeps cleanup working", () => {
    const s = scope("h-first", "space-first", 5);
    const path = "src/only-huge.ts";
    const huge = "𝕏".repeat(30_000);
    publishDiagnostics(path, [item(9, huge)], s);

    const page = readDiagnostics(s, path);
    expect(page.status).toBe("ok");
    expect(bytesOf(page)).toBeLessThanOrEqual(MAX_PAGE_BYTES);
    expect(page.nextOffset).toBeUndefined();
    expect(page.items).toHaveLength(1);
    expect(page.items[0].message.length).toBeLessThan(huge.length);
    // Truncation never leaves a lone surrogate at the end.
    const last = page.items[0].message.charCodeAt(
      page.items[0].message.length - 1,
    );
    expect(last >= 0xd800 && last <= 0xdbff).toBe(false);

    clearDiagnostics(path, s);
    expect(readDiagnostics(s, path).status).toBe("not_analyzed");
  });

  it("keeps the unscoped API working", () => {
    const path = "src/legacy.ts";
    publishDiagnostics(path, [
      { severity: "error", message: "err", line: 1, column: 1 },
      { severity: "warning", message: "warn", line: 2, column: 1 },
    ]);
    flush();
    expect(diagnosticsByPath()[path]).toMatchObject({ errors: 1, warnings: 1 });
    clearDiagnostics(path);
    flush();
    expect(path in diagnosticsByPath()).toBe(false);
  });
});
