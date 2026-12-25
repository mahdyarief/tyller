import {
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import { type Box, type EdgeGeometry, edgeGeometry } from "./geometry";
import type { DiagramDoc, DiagramEdge, DiagramNode } from "./model";

type Props = {
  doc: DiagramDoc;
};

function paint(value?: string) {
  return value &&
    /^(?:#[0-9a-f]{3,8}|[a-z]+|(?:rgb|hsl)a?\([0-9., %/]+\))$/i.test(value)
    ? value
    : undefined;
}

const MIN_ZOOM = 0.25;
const MAX_ZOOM = 2.5;
export default function DiagramCanvas(props: Props) {
  let surface: HTMLElement | undefined;
  const [view, setView] = createSignal({ x: 40, y: 40, k: 1 });

  const arrowId = createUniqueId();
  const nodes = () => props.doc.nodes;
  const boxById = createMemo(
    () => new Map(nodes().map((node) => [node.id, node])),
  );
  let endGesture: (() => void) | undefined;
  function track(move: (e: PointerEvent) => void, up: () => void) {
    endGesture?.();
    function cleanup() {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("blur", cancel);
      endGesture = undefined;
    }
    function finish() {
      cleanup();
      up();
    }
    function cancel() {
      cleanup();
    }
    endGesture = cancel;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", cancel);
  }
  function pan(event: PointerEvent) {
    if (event.button !== 0 || (event.target as Element).closest("[data-node]"))
      return;
    const startX = event.clientX;
    const startY = event.clientY;
    const origin = view();
    function move(e: PointerEvent) {
      setView({
        ...origin,
        x: origin.x + e.clientX - startX,
        y: origin.y + e.clientY - startY,
      });
    }
    track(move, () => {});
  }

  function fit() {
    const items = nodes();
    if (!surface || !items.length) return;
    const { clientWidth: w, clientHeight: h } = surface;
    if (w <= 40 || h <= 40) return;
    const left = Math.min(...items.map((n) => n.x));
    const top = Math.min(...items.map((n) => n.y));
    const right = Math.max(...items.map((n) => n.x + n.w));
    const bottom = Math.max(...items.map((n) => n.y + n.h));
    const k = Math.min(1, (w - 40) / (right - left), (h - 40) / (bottom - top));
    setView({
      x: (w - (left + right) * k) / 2,
      y: (h - (top + bottom) * k) / 2,
      k,
    });
  }
  onSettled(() => {
    const frame = requestAnimationFrame(fit);
    return () => cancelAnimationFrame(frame);
  });
  function zoomBy(factor: number) {
    const x = (surface?.clientWidth ?? 0) / 2;
    const y = (surface?.clientHeight ?? 0) / 2;
    setView((v) => {
      const k = Math.min(
        MAX_ZOOM,
        Math.max(Math.min(v.k, MIN_ZOOM), v.k * factor),
      );
      return { x: x - ((x - v.x) * k) / v.k, y: y - ((y - v.y) * k) / v.k, k };
    });
  }

  function onWheel(event: WheelEvent) {
    if (!event.ctrlKey && !event.metaKey) {
      setView((v) => ({ ...v, x: v.x - event.deltaX, y: v.y - event.deltaY }));
      event.preventDefault();
      return;
    }
    event.preventDefault();
    zoomBy(event.deltaY < 0 ? 1.1 : 0.9);
  }

  const edges = createMemo(() =>
    props.doc.edges.flatMap((edge) => {
      const g = edgeGeometry(edge, boxById());
      return g ? [{ edge, g }] : [];
    }),
  );

  onCleanup(() => endGesture?.());

  return (
    <div class="flex h-full min-h-0 flex-col bg-koma-bg text-xs text-koma-fg">
      <div
        role="toolbar"
        aria-label="Diagram tools"
        class="flex flex-wrap items-center gap-1 border-b border-koma-border px-2 py-1"
      >
        <span>Legacy .diag preview</span>{" "}
        <div class="ml-auto flex items-center gap-1">
          <button
            type="button"
            class="h-6 rounded-md border border-koma-border px-2 text-xs hover:bg-koma-hover"
            disabled={!nodes().length}
            onClick={fit}
          >
            Fit
          </button>
          <button
            type="button"
            aria-label="Zoom out"
            onClick={() => zoomBy(0.9)}
            class="h-6 w-6 rounded-md border border-koma-border text-xs outline-none hover:bg-foreground/[0.06] focus-visible:ring-1 focus-visible:ring-primary/50"
          >
            -
          </button>
          <span class="w-10 text-center text-[11px] tabular-nums text-muted-foreground">
            {Math.round(view().k * 100)}%
          </span>
          <button
            type="button"
            aria-label="Zoom in"
            onClick={() => zoomBy(1.1)}
            class="h-6 w-6 rounded-md border border-koma-border text-xs outline-none hover:bg-foreground/[0.06] focus-visible:ring-1 focus-visible:ring-primary/50"
          >
            +
          </button>
        </div>
      </div>

      <section
        ref={surface}
        onPointerDown={pan}
        onWheel={onWheel}
        aria-label="Diagram canvas"
        class="relative min-h-0 flex-1 overflow-hidden cursor-grab touch-none"
      >
        <svg
          class="block h-full w-full touch-none select-none"
          role="presentation"
        >
          <g
            transform={`translate(${view().x} ${view().y}) scale(${view().k})`}
          >
            <defs>
              <marker
                id={arrowId}
                viewBox="0 0 10 10"
                refX="9"
                refY="5"
                markerWidth="7"
                markerHeight="7"
                orient="auto-start-reverse"
              >
                <path d="M 0 0 L 10 5 L 0 10 z" fill="currentColor" />
              </marker>
            </defs>
            <For each={edges()}>
              {({ edge, g }) => <EdgeLine marker={arrowId} edge={edge} g={g} />}
            </For>
            <For each={nodes()}>
              {(node) => (
                <NodeShape node={node} box={boxById().get(node.id) ?? node} />
              )}
            </For>
          </g>
        </svg>
        <Show when={!nodes().length}>
          <p class="pointer-events-none absolute inset-0 flex items-center justify-center text-[11px] text-muted-foreground">
            Empty diagram.
          </p>
        </Show>
      </section>
    </div>
  );
}

function shapePath(kind: string, b: Box): string | null {
  const { x, y, w, h } = b;
  const cx = x + w / 2;
  const cy = y + h / 2;
  switch (kind) {
    case "ellipse":
      return `M ${x} ${cy} a ${w / 2} ${h / 2} 0 1 0 ${w} 0 a ${w / 2} ${h / 2} 0 1 0 ${-w} 0 Z`;
    case "diamond":
      return `M ${cx} ${y} L ${x + w} ${cy} L ${cx} ${y + h} L ${x} ${cy} Z`;
    case "triangle":
      return `M ${cx} ${y} L ${x + w} ${y + h} L ${x} ${y + h} Z`;
    case "hexagon": {
      const i = Math.min(w * 0.2, h * 0.5);
      return `M ${x + i} ${y} L ${x + w - i} ${y} L ${x + w} ${cy} L ${x + w - i} ${y + h} L ${x + i} ${y + h} L ${x} ${cy} Z`;
    }
    case "parallelogram":
      return `M ${x + w * 0.2} ${y} L ${x + w} ${y} L ${x + w * 0.8} ${y + h} L ${x} ${y + h} Z`;
    case "trapezoid":
      return `M ${x + w * 0.2} ${y} L ${x + w * 0.8} ${y} L ${x + w} ${y + h} L ${x} ${y + h} Z`;
    case "cylinder": {
      const ry = Math.min(h * 0.15, 12);
      return `M ${x} ${y + ry} a ${w / 2} ${ry} 0 0 1 ${w} 0 V ${y + h - ry} a ${w / 2} ${ry} 0 0 1 ${-w} 0 Z`;
    }
    default:
      return null;
  }
}

function NodeShape(props: { node: DiagramNode; box: Box }) {
  const kind = () => props.node.kind;
  const radius = () =>
    kind() === "rounded" || kind() === "stadium" || kind() === "process"
      ? Math.min(props.box.h / 2, kind() === "rounded" ? 12 : props.box.h / 2)
      : 0;
  const fill = () =>
    paint(props.node.fillColor) ??
    (kind() === "text" || kind() === "group"
      ? "transparent"
      : "var(--color-koma-panel)");
  const stroke = () =>
    paint(props.node.strokeColor) ??
    (kind() === "text" || kind() === "group"
      ? "transparent"
      : "var(--color-koma-dim)");
  const path = () => shapePath(kind(), props.box);
  const pivot = () =>
    `${props.box.x + props.box.w / 2} ${props.box.y + props.box.h / 2}`;
  const rotate = () =>
    props.node.rotation
      ? `rotate(${props.node.rotation} ${pivot()})`
      : undefined;
  const showsRows = () =>
    kind() === "table" && (props.node.rows?.length ?? 0) > 0;

  return (
    <g data-node={props.node.id} aria-label={props.node.text || kind()}>
      <Show
        when={path()}
        fallback={
          <rect
            x={props.box.x}
            y={props.box.y}
            width={props.box.w}
            height={props.box.h}
            rx={radius()}
            fill={fill()}
            stroke={stroke()}
            stroke-width={1}
            transform={rotate()}
          />
        }
      >
        {(d) => (
          <path
            d={d()}
            fill={fill()}
            stroke={stroke()}
            stroke-width={1}
            transform={rotate()}
          />
        )}
      </Show>
      <Show when={showsRows()}>
        <line
          x1={props.box.x}
          y1={props.box.y + 30}
          x2={props.box.x + props.box.w}
          y2={props.box.y + 30}
          stroke={stroke()}
          transform={rotate()}
        />
        <For each={props.node.rows?.slice(0, 12)}>
          {(row, i) => (
            <text
              x={props.box.x + 10}
              y={props.box.y + 30 + (i() + 0.7) * 22}
              class="fill-current text-[11px]"
              transform={rotate()}
            >
              {row.name}
              {row.type ? ` : ${row.type}` : ""}
            </text>
          )}
        </For>
      </Show>
      <text
        x={props.box.x + props.box.w / 2}
        y={props.box.y + (showsRows() ? 20 : props.box.h / 2)}
        text-anchor="middle"
        dominant-baseline={showsRows() ? "middle" : "central"}
        fill={paint(props.node.textColor) ?? "currentColor"}
        transform={rotate()}
        class="pointer-events-none text-[12px]"
      >
        {props.node.text}
      </text>
    </g>
  );
}

function EdgeLine(props: {
  marker: string;
  edge: DiagramEdge;
  g: EdgeGeometry;
}) {
  const stroke = () => paint(props.edge.color) ?? "var(--color-koma-dim)";
  const midX = () =>
    `M ${props.g.start.x} ${props.g.start.y} L ${props.g.end.x} ${props.g.end.y}`;
  return (
    <g
      data-edge={props.edge.id}
      aria-label={
        props.edge.text || `Edge ${props.edge.from} to ${props.edge.to}`
      }
    >
      <path
        d={midX()}
        fill="none"
        stroke={stroke()}
        stroke-width={1.5}
        marker-end={`url(#${props.marker})`}
        style={{ color: stroke() }}
      />
      <Show when={props.edge.text}>
        <text
          x={props.g.label.x}
          y={props.g.label.y - 4}
          text-anchor="middle"
          class="pointer-events-none fill-current text-[11px]"
        >
          {props.edge.text}
        </text>
      </Show>
    </g>
  );
}
