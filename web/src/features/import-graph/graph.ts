import {
  EMPTY_CONFIG,
  type ImportKind,
  isIgnored,
  parseImports,
  resolveCandidate,
  specifierTarget,
  type TsConfig,
} from "./parser";

export type GraphNode = {
  id: string;
  rel: string;
  imports: string[];
  importedBy: string[];
};

export type GraphEdge = {
  from: string;
  to: string;
  kind: ImportKind;
};

export type ImportGraph = {
  nodes: GraphNode[];
  edges: GraphEdge[];
  cycles: string[][];
  external: number;
  unresolved: number;
  dynamicUnresolved: number;
  ignored: number;
};

export type GraphFile = { rel: string; content: string };

export const EXPORT_FILENAME = "import-graph.mmd";

function fnv(rel: string, seed: number): string {
  let hash = seed;
  for (let i = 0; i < rel.length; i++) {
    hash ^= rel.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

/** Deterministic node id derived only from the workspace-relative path. */
export function nodeId(rel: string): string {
  return `n_${fnv(rel, 0x811c9dc5)}${fnv(rel, 0x9e3779b1)}`;
}

export function buildGraph(
  files: GraphFile[],
  config: TsConfig = EMPTY_CONFIG,
  ignoredHint = 0,
): ImportGraph {
  const known = new Set<string>();
  let ignored = ignoredHint;
  for (const file of files) {
    const rel = file.rel.replace(/\\/g, "/");
    if (isIgnored(rel)) ignored++;
    else known.add(rel);
  }
  const importsByRel = new Map<string, GraphFile["content"]>();
  for (const file of files) {
    const rel = file.rel.replace(/\\/g, "/");
    if (known.has(rel) && !importsByRel.has(rel)) {
      importsByRel.set(rel, file.content);
    }
  }
  const edges: GraphEdge[] = [];
  const outgoing = new Map<string, Set<string>>();
  const incoming = new Map<string, Set<string>>();
  const edgeKeys = new Set<string>();
  let external = 0;
  let unresolved = 0;
  let dynamicUnresolved = 0;
  for (const rel of Array.from(known).sort((a, b) => a.localeCompare(b))) {
    const parsed = parseImports(importsByRel.get(rel) ?? "");
    dynamicUnresolved += parsed.dynamicUnresolved;
    for (const item of parsed.imports) {
      const target = specifierTarget(rel, item.specifier, config);
      if (!target) {
        if (!item.specifier.startsWith(".")) external++;
        else unresolved++;
        continue;
      }
      const resolved = resolveCandidate(target.candidate, known);
      if (!resolved) {
        if (target.maybeInternal) unresolved++;
        else external++;
        continue;
      }
      const key = `${rel}\0${resolved}\0${item.kind}`;
      if (edgeKeys.has(key)) continue;
      edgeKeys.add(key);
      edges.push({ from: rel, to: resolved, kind: item.kind });
      if (!outgoing.has(rel)) outgoing.set(rel, new Set());
      outgoing.get(rel)?.add(resolved);
      if (!incoming.has(resolved)) incoming.set(resolved, new Set());
      incoming.get(resolved)?.add(rel);
    }
  }
  edges.sort(
    (a, b) =>
      a.from.localeCompare(b.from) ||
      a.to.localeCompare(b.to) ||
      a.kind.localeCompare(b.kind),
  );
  const nodes: GraphNode[] = Array.from(known)
    .sort((a, b) => a.localeCompare(b))
    .map((rel) => ({
      id: nodeId(rel),
      rel,
      imports: Array.from(outgoing.get(rel) ?? []).sort((a, b) =>
        a.localeCompare(b),
      ),
      importedBy: Array.from(incoming.get(rel) ?? []).sort((a, b) =>
        a.localeCompare(b),
      ),
    }));
  return {
    nodes,
    edges,
    cycles: findCycles(known, outgoing),
    external,
    unresolved,
    dynamicUnresolved,
    ignored,
  };
}

function findCycles(
  known: Set<string>,
  outgoing: Map<string, Set<string>>,
): string[][] {
  const order: string[] = [];
  const visited = new Set<string>();
  const sorted = Array.from(known).sort((a, b) => a.localeCompare(b));
  for (const start of sorted) {
    if (visited.has(start)) continue;
    const stack: [string, boolean][] = [[start, false]];
    while (stack.length) {
      const [rel, expanded] = stack.pop() as [string, boolean];
      if (expanded) {
        order.push(rel);
        continue;
      }
      if (visited.has(rel)) continue;
      visited.add(rel);
      stack.push([rel, true]);
      const next = Array.from(outgoing.get(rel) ?? []).sort((a, b) =>
        b.localeCompare(a),
      );
      for (const target of next) {
        if (!visited.has(target)) stack.push([target, false]);
      }
    }
  }
  const reverse = new Map<string, string[]>();
  for (const rel of known) reverse.set(rel, []);
  for (const [from, targets] of outgoing) {
    for (const to of targets) reverse.get(to)?.push(from);
  }
  const assigned = new Set<string>();
  const cycles: string[][] = [];
  for (let i = order.length - 1; i >= 0; i--) {
    const start = order[i];
    if (assigned.has(start)) continue;
    const component: string[] = [];
    const stack = [start];
    assigned.add(start);
    while (stack.length) {
      const rel = stack.pop() as string;
      component.push(rel);
      for (const prev of reverse.get(rel) ?? []) {
        if (!assigned.has(prev)) {
          assigned.add(prev);
          stack.push(prev);
        }
      }
    }
    const cyclic =
      component.length > 1 ||
      (component.length === 1 && outgoing.get(component[0])?.has(component[0]));
    if (cyclic) cycles.push(component.sort((a, b) => a.localeCompare(b)));
  }
  return cycles.sort((a, b) => a[0].localeCompare(b[0]));
}

/** Escapes a label for a double-quoted Mermaid node label. */
export function escapeLabel(label: string): string {
  return label
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/\r?\n/g, " ");
}

/** Builds a deterministic Mermaid flowchart: stable ids, escaped labels. */
export function toMermaid(graph: ImportGraph): string {
  const lines = [
    "%% tyller import graph",
    "%% nodes: " +
      graph.nodes.length +
      " edges: " +
      graph.edges.length +
      " external: " +
      graph.external +
      " unresolved: " +
      graph.unresolved +
      " ignored: " +
      graph.ignored,
    "graph LR",
  ];
  for (const node of graph.nodes) {
    lines.push(`  ${node.id}["${escapeLabel(node.rel)}"]`);
  }
  for (const edge of graph.edges) {
    const from = nodeId(edge.from);
    const to = nodeId(edge.to);
    lines.push(
      edge.kind === "static" ? `  ${from} --> ${to}` : `  ${from} -.-> ${to}`,
    );
  }
  return `${lines.join("\n")}\n`;
}

export function joinPath(root: string, rel: string): string {
  return `${root.replace(/[\\/]+$/, "")}/${rel}`;
}
