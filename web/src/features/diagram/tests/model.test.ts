import { describe, expect, it } from "vitest";
import {
  DIAGRAM_GRID,
  emptyDiagram,
  parseDiagram,
  serializeDiagram,
} from "../model";

function read(text: string) {
  const { doc, error } = parseDiagram(text);
  expect(error).toBeNull();
  return doc;
}

describe("parseDiagram", () => {
  it("reads an empty file as an empty diagram", () => {
    expect(parseDiagram("")).toEqual({ doc: emptyDiagram(), error: null });
    expect(parseDiagram("  \n ")).toEqual({ doc: emptyDiagram(), error: null });
  });

  it("fills defaults for a bare document", () => {
    const doc = read("{}");
    expect(doc).toEqual({
      snap: true,
      grid: DIAGRAM_GRID,
      nodes: [],
      edges: [],
    });
  });

  it("reads a Koma table with nested rows and an edge", () => {
    const text = JSON.stringify({
      snap: false,
      grid: 24,
      nodes: [
        {
          id: "t1",
          kind: "table",
          x: 10,
          y: 20,
          w: 200,
          h: 120,
          text: "users",
          dialect: "document",
          rows: [
            { id: "r1", name: "_id", type: "objectId", key: "pk" },
            {
              id: "r2",
              name: "address",
              type: "object",
              children: [{ id: "r3", name: "city", type: "string" }],
            },
          ],
        },
      ],
      edges: [
        { id: "e1", from: "t1", to: "t1", text: "self", color: "#ff0000" },
      ],
    });
    const doc = read(text);
    expect(doc.snap).toBe(false);
    expect(doc.grid).toBe(24);
    expect(doc.nodes[0].rows?.[1].children?.[0]).toMatchObject({
      id: "r3",
      name: "city",
      type: "string",
    });
    expect(doc.edges[0]).toMatchObject({
      id: "e1",
      from: "t1",
      to: "t1",
      text: "self",
      color: "#ff0000",
    });
  });

  it("keeps detail and unknown fields across a round trip", () => {
    const text = JSON.stringify({
      version: 3,
      nodes: [
        {
          id: "n1",
          kind: "rect",
          x: 0,
          y: 0,
          w: 80,
          h: 40,
          text: "A",
          detail: "Notes",
          rotation: 45,
          parent: "g1",
          custom: { nested: [1, 2] },
        },
      ],
      edges: [{ id: "e1", from: "n1", to: "n1", route: "curved" }],
      extra: true,
    });
    const doc = read(text);
    expect(doc.nodes[0]).toMatchObject({
      detail: "Notes",
      rotation: 45,
      parent: "g1",
      custom: { nested: [1, 2] },
    });
    expect(doc.edges[0]).toMatchObject({ route: "curved" });

    const again = read(serializeDiagram(doc));
    expect(again).toEqual(doc);
    expect(
      (JSON.parse(serializeDiagram(doc)) as Record<string, unknown>).extra,
    ).toBe(true);
  });

  it("reports malformed JSON", () => {
    const { doc, error } = parseDiagram("{ nope");
    expect(error).toBe("Not valid JSON");
    expect(doc).toEqual(emptyDiagram());
  });

  it("rejects a non-object document", () => {
    for (const text of ["[]", "null", "42", '"hi"']) {
      expect(parseDiagram(text).error).not.toBeNull();
    }
  });

  it("rejects nodes and edges that are not lists", () => {
    expect(parseDiagram('{"nodes":{}}').error).not.toBeNull();
    expect(parseDiagram('{"edges":"x"}').error).not.toBeNull();
  });

  it("rejects duplicate node and edge ids", () => {
    const node = { id: "a", kind: "rect", x: 0, y: 0, w: 1, h: 1, text: "" };
    const edge = { id: "e", from: "a", to: "a" };
    expect(
      parseDiagram(JSON.stringify({ nodes: [node, { ...node }] })).error,
    ).toBe("Duplicate node id a");
    expect(
      parseDiagram(JSON.stringify({ edges: [edge, { ...edge }] })).error,
    ).toBe("Duplicate edge id e");
  });

  it("rejects duplicate row ids across nesting", () => {
    const text = JSON.stringify({
      nodes: [
        {
          id: "t",
          kind: "table",
          x: 0,
          y: 0,
          w: 10,
          h: 10,
          text: "t",
          rows: [{ id: "r", name: "a", children: [{ id: "r", name: "b" }] }],
        },
      ],
    });
    expect(parseDiagram(text).error).toBe("Duplicate row id r");
  });

  it("requires a non-empty node and edge id", () => {
    const node = { id: "", kind: "rect", x: 0, y: 0, w: 1, h: 1, text: "" };
    expect(parseDiagram(JSON.stringify({ nodes: [node] })).error).toBe(
      "A diagram node is missing its id",
    );
    const edge = { id: "e", from: "", to: "a" };
    expect(parseDiagram(JSON.stringify({ edges: [edge] })).error).toBe(
      "A diagram edge is missing its from",
    );
  });

  it("requires finite bounds", () => {
    const base = { id: "a", kind: "rect", x: 0, y: 0, w: 10, h: 10, text: "" };
    for (const bad of [
      { ...base, x: "0" },
      { ...base, y: [] },
      { ...base, w: Number.POSITIVE_INFINITY },
      { ...base, h: Number.NaN },
    ]) {
      expect(
        parseDiagram(JSON.stringify({ nodes: [bad] })).error,
      ).not.toBeNull();
    }
  });

  it("rejects a non-positive grid", () => {
    expect(parseDiagram('{"grid":0}').error).not.toBeNull();
    expect(parseDiagram('{"grid":-4}').error).not.toBeNull();
    expect(parseDiagram('{"grid":"16"}').error).not.toBeNull();
  });

  it("rejects a non-boolean snap", () => {
    expect(parseDiagram('{"snap":"yes"}').error).not.toBeNull();
  });

  it("rejects prototype keys instead of dropping them", () => {
    const polluted = JSON.stringify({
      nodes: [{ id: "a", kind: "rect", x: 0, y: 0, w: 1, h: 1, text: "" }],
      edges: [],
    }).replace('"nodes"', '"__proto__":{"polluted":true},"nodes"');
    const { doc, error } = parseDiagram(polluted);
    expect(error).toBe("Diagram contains unsupported keys");
    expect(doc).toEqual(emptyDiagram());
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  it("rejects too many nodes", () => {
    const nodes = Array.from({ length: 5001 }, (_, i) => ({
      id: `n${i}`,
      kind: "rect",
      x: 0,
      y: 0,
      w: 1,
      h: 1,
      text: "",
    }));
    expect(parseDiagram(JSON.stringify({ nodes })).error).toBe(
      "Diagram has too many nodes",
    );
  });

  it("rejects deeply nested rows", () => {
    type R = { id: string; name: string; children?: R[] };
    let row: R = { id: "leaf", name: "leaf" };
    for (let depth = 0; depth < 10; depth += 1) {
      row = { id: `r${depth}`, name: "x", children: [row] };
    }
    const text = JSON.stringify({
      nodes: [
        {
          id: "t",
          kind: "table",
          x: 0,
          y: 0,
          w: 1,
          h: 1,
          text: "",
          rows: [row],
        },
      ],
    });
    expect(parseDiagram(text).error).toBe(
      "Diagram table rows are nested too deeply",
    );
  });
});

describe("serializeDiagram", () => {
  it("writes a parseable document", () => {
    const doc = emptyDiagram();
    doc.snap = false;
    doc.grid = 8;
    doc.nodes.push({
      id: "a",
      kind: "rect",
      x: 0,
      y: 0,
      w: 10,
      h: 10,
      text: "A",
      fillColor: "#123456",
    });
    doc.edges.push({ id: "e", from: "a", to: "a", text: "loop" });
    expect(read(serializeDiagram(doc))).toEqual(doc);
  });
});
