export type DiagramDoc = {
  snap: boolean;
  grid: number;
  nodes: DiagramNode[];
  edges: DiagramEdge[];
};

export type DiagramNode = {
  id: string;
  kind: string;
  x: number;
  y: number;
  w: number;
  h: number;
  text: string;
  fillColor?: string;
  strokeColor?: string;
  textColor?: string;
  rotation?: number;
  rows?: DiagramRow[];
};

/** Koma tables nest fields; rows keep their children through a round trip. */
export type DiagramRow = {
  id: string;
  name: string;
  type?: string;
  children?: DiagramRow[];
};

export type DiagramEdge = {
  id: string;
  from: string;
  to: string;
  text?: string;
  color?: string;
};

export const DIAGRAM_GRID = 16;

const MAX_NODES = 5000;
const MAX_EDGES = 20000;
const MAX_ROWS = 1000;
const MAX_ROW_DEPTH = 8;
const MAX_DEPTH = 32;
const BAD = "This file is not a diagram";

class ParseError extends Error {}

export function emptyDiagram(): DiagramDoc {
  return { snap: true, grid: DIAGRAM_GRID, nodes: [], edges: [] };
}

export function parseDiagram(text: string): {
  doc: DiagramDoc;
  error: string | null;
} {
  if (!text.trim()) return { doc: emptyDiagram(), error: null };
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { doc: emptyDiagram(), error: "Not valid JSON" };
  }
  try {
    return { doc: readDoc(value), error: null };
  } catch (error) {
    return {
      doc: emptyDiagram(),
      error: error instanceof ParseError ? error.message : BAD,
    };
  }
}

export function serializeDiagram(doc: DiagramDoc): string {
  return JSON.stringify({
    ...doc,
    snap: doc.snap,
    grid: doc.grid,
    nodes: doc.nodes.map((node) => ({ ...node })),
    edges: doc.edges.map((edge) => ({ ...edge })),
  });
}

function readDoc(value: unknown): DiagramDoc {
  if (!isRecord(value)) throw new ParseError(BAD);
  if (hasUnsafeKey(value, 0)) {
    throw new ParseError("Diagram contains unsupported keys");
  }
  const rawNodes = value.nodes ?? [];
  const rawEdges = value.edges ?? [];
  if (!Array.isArray(rawNodes)) {
    throw new ParseError("Diagram nodes must be a list");
  }
  if (!Array.isArray(rawEdges)) {
    throw new ParseError("Diagram edges must be a list");
  }
  if (rawNodes.length > MAX_NODES) {
    throw new ParseError("Diagram has too many nodes");
  }
  if (rawEdges.length > MAX_EDGES) {
    throw new ParseError("Diagram has too many edges");
  }
  const snap = value.snap;
  if (snap !== undefined && typeof snap !== "boolean") {
    throw new ParseError("Diagram snap must be true or false");
  }
  return {
    ...value,
    snap: snap ?? true,
    grid: readGrid(value.grid),
    nodes: readNodes(rawNodes),
    edges: readEdges(rawEdges),
  };
}

function readGrid(value: unknown): number {
  if (value === undefined) return DIAGRAM_GRID;
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
    throw new ParseError("Diagram grid must be a positive number");
  }
  return value;
}

function readNodes(items: unknown[]): DiagramNode[] {
  const seen = new Set<string>();
  return items.map((item) => {
    const node = readNode(item);
    if (seen.has(node.id)) {
      throw new ParseError(`Duplicate node id ${node.id}`);
    }
    seen.add(node.id);
    return node;
  });
}

function readNode(value: unknown): DiagramNode {
  if (!isRecord(value)) throw new ParseError("A diagram node is not an object");
  const id = readId(value, "id", "node");
  const kind = readId(value, "kind", "node");
  if (typeof value.text !== "string") {
    throw new ParseError("A diagram node is missing its text");
  }
  const node: DiagramNode = {
    ...value,
    id,
    kind,
    x: readFinite(value, "x"),
    y: readFinite(value, "y"),
    w: readFinite(value, "w"),
    h: readFinite(value, "h"),
    text: value.text,
  };
  if (node.w <= 0 || node.h <= 0) {
    throw new ParseError("Diagram shapes require positive dimensions");
  }
  for (const key of ["fillColor", "strokeColor", "textColor"]) {
    readOptionalText(value, key);
  }
  if (value.rotation !== undefined) readFinite(value, "rotation");
  if (value.rows !== undefined) {
    node.rows = readRows(value.rows, 0, new Set(), {
      left: MAX_ROWS,
    });
  }
  return node;
}

function readEdges(items: unknown[]): DiagramEdge[] {
  const seen = new Set<string>();
  return items.map((item) => {
    if (!isRecord(item))
      throw new ParseError("A diagram edge is not an object");
    const edge: DiagramEdge = {
      ...item,
      id: readId(item, "id", "edge"),
      from: readId(item, "from", "edge"),
      to: readId(item, "to", "edge"),
    };
    if (seen.has(edge.id)) {
      throw new ParseError(`Duplicate edge id ${edge.id}`);
    }
    seen.add(edge.id);
    readOptionalText(item, "text");
    readOptionalText(item, "color");
    return edge;
  });
}

function readRows(
  value: unknown,
  depth: number,
  seen: Set<string>,
  budget: { left: number },
): DiagramRow[] {
  if (!Array.isArray(value)) {
    throw new ParseError("Diagram table rows must be a list");
  }
  if (depth > MAX_ROW_DEPTH) {
    throw new ParseError("Diagram table rows are nested too deeply");
  }
  return value.map((item) => {
    if (!isRecord(item)) {
      throw new ParseError("A diagram table row is not an object");
    }
    const id = readId(item, "id", "row");
    if (seen.has(id)) throw new ParseError(`Duplicate row id ${id}`);
    seen.add(id);
    budget.left -= 1;
    if (budget.left < 0) {
      throw new ParseError("Diagram has too many table rows");
    }
    if (typeof item.name !== "string") {
      throw new ParseError("A diagram table row is missing its name");
    }
    const row: DiagramRow = { ...item, id, name: item.name };
    const type = readOptionalText(item, "type");
    if (type !== undefined) row.type = type;
    if (item.children !== undefined) {
      row.children = readRows(item.children, depth + 1, seen, budget);
    }
    return row;
  });
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readId(
  row: Record<string, unknown>,
  key: string,
  label: string,
): string {
  const value = row[key];
  if (typeof value !== "string" || !value) {
    throw new ParseError(`A diagram ${label} is missing its ${key}`);
  }
  return value;
}

function readFinite(row: Record<string, unknown>, key: string): number {
  const value = row[key];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new ParseError(`Diagram ${key} must be a finite number`);
  }
  return value;
}

function readOptionalText(
  row: Record<string, unknown>,
  key: string,
): string | undefined {
  const value = row[key];
  if (value === undefined) return undefined;
  if (typeof value !== "string") {
    throw new ParseError(`Diagram ${key} must be text`);
  }
  return value;
}

/** A key that could reach a prototype or a stack overflow is refused whole. */
function hasUnsafeKey(value: unknown, depth: number): boolean {
  if (depth > MAX_DEPTH) return true;
  if (Array.isArray(value)) {
    return value.some((item) => hasUnsafeKey(item, depth + 1));
  }
  if (!isRecord(value)) return false;
  for (const key of Object.keys(value)) {
    if (key === "__proto__" || key === "prototype" || key === "constructor") {
      return true;
    }
    if (hasUnsafeKey(value[key], depth + 1)) return true;
  }
  return false;
}
