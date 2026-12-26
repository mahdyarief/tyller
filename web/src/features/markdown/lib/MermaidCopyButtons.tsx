import { writeClipboardText } from "@/core/textClipboard";
import { svgNaturalSize } from "@/features/editor/lib/zoomPan";
import { Icon } from "@/ui/icon";
import { toast } from "@/ui/toast";
import { Copy01Icon } from "@hugeicons/core-free-icons";
import { createSignal } from "solid-js";
import { mermaidTheme, renderMermaid } from "../loadMermaid";
import {
  DIAGRAM_TOO_LARGE_MESSAGE,
  pngSize,
  standaloneSvg,
} from "./mermaidExport";
import {
  canvasToPngBlob,
  downloadBlob,
  writePngClipboard,
} from "./pngClipboard";

/** The current theme's background colour, for the PNG's opaque backing. */
function themeBackground(): string {
  return (
    getComputedStyle(document.documentElement)
      .getPropertyValue("--background")
      .trim() || (mermaidTheme() === "dark" ? "#141414" : "#ffffff")
  );
}

const errorText = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

/**
 * Rasterizes the diagram at twice its natural size. Mermaid's default HTML
 * labels taint a canvas, so the PNG needs a second render with SVG labels.
 */
async function diagramPng(
  code: string,
  displaySvg?: () => string | null,
): Promise<Blob> {
  const svg = displaySvg
    ? displaySvg()
    : await renderMermaid(code, mermaidTheme(), {
        htmlLabels: false,
        flowchart: { htmlLabels: false },
      });
  if (!svg) throw new Error("Diagram is not rendered yet");
  const size = pngSize(svgNaturalSize(svg));
  if (!size.ok) throw new Error(DIAGRAM_TOO_LARGE_MESSAGE);
  const url = URL.createObjectURL(
    new Blob([standaloneSvg(svg)], { type: "image/svg+xml" }),
  );
  try {
    const image = new Image();
    await new Promise<void>((resolve, reject) => {
      image.onload = () => resolve();
      image.onerror = () =>
        reject(new Error("Could not load the diagram image"));
      image.src = url;
    });
    const canvas = document.createElement("canvas");
    canvas.width = size.width;
    canvas.height = size.height;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Could not create a PNG image");
    context.fillStyle = themeBackground();
    context.fillRect(0, 0, size.width, size.height);
    context.drawImage(image, 0, 0, size.width, size.height);
    return await canvasToPngBlob(canvas);
  } finally {
    URL.revokeObjectURL(url);
  }
}

/** Copy and download actions for one diagram; only one runs at a time. */
export function createMermaidCopy(
  code: () => string,
  displaySvg: () => string | null,
  pngSvg?: () => string | null,
) {
  const [busy, setBusy] = createSignal(false);
  let running = false;
  const run = async (task: () => Promise<void>) => {
    if (running) return;
    running = true;
    setBusy(true);
    try {
      await task();
    } catch (error) {
      toast.error("Copy failed", { description: errorText(error) });
    } finally {
      running = false;
      setBusy(false);
    }
  };

  return {
    busy,
    copySvg: () =>
      void run(async () => {
        const svg = displaySvg();
        if (!svg) throw new Error("Diagram is not rendered yet");
        const text = standaloneSvg(svg);
        await writeClipboardText(text);
        // Additionally image/svg+xml where ClipboardItem supports that type.
        try {
          if (
            typeof ClipboardItem !== "undefined" &&
            navigator.clipboard?.write &&
            ClipboardItem.supports?.("image/svg+xml")
          ) {
            await navigator.clipboard.write([
              new ClipboardItem({
                "image/svg+xml": new Blob([text], { type: "image/svg+xml" }),
              }),
            ]);
          }
        } catch {
          // The text copy above already succeeded.
        }
        toast.success("Copied as SVG");
      }),
    copyPng: () =>
      void run(async () => {
        const blob = await diagramPng(
          code(),
          pngSvg,
        );
        try {
          await writePngClipboard(blob);
          toast.success("Copied as PNG");
        } catch (error) {
          // No clipboard path here (for example plain HTTP on a phone).
          downloadBlob(blob, "diagram.png");
          toast(
            "Copied as PNG is not available here — downloaded diagram.png",
            {
              description: errorText(error),
            },
          );
        }
      }),
    downloadPng: () =>
      void run(async () => {
        downloadBlob(
          await diagramPng(code(), pngSvg),
          "diagram.png",
        );
        toast.success("Downloaded diagram.png");
      }),
  };
}

export type MermaidCopy = ReturnType<typeof createMermaidCopy>;

/** Copy PNG / Copy SVG buttons, next to `ZoomControls`. */
export function MermaidCopyButtons(props: { copy: MermaidCopy }) {
  const button =
    "flex items-center gap-1 rounded-md border border-border bg-popover px-2 py-1 text-xs shadow-sm text-muted-foreground hover:text-foreground disabled:opacity-50";
  return (
    <span class="flex items-center gap-1">
      <button
        type="button"
        onClick={() => props.copy.copyPng()}
        disabled={props.copy.busy()}
        title="Copy PNG"
        aria-label="Copy diagram as PNG"
        class={button}
      >
        <Icon icon={Copy01Icon} size={12} />
        PNG
      </button>
      <button
        type="button"
        onClick={() => props.copy.copySvg()}
        disabled={props.copy.busy()}
        title="Copy SVG"
        aria-label="Copy diagram as SVG"
        class={button}
      >
        <Icon icon={Copy01Icon} size={12} />
        SVG
      </button>
    </span>
  );
}
