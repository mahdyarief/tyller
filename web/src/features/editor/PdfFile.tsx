import type { WorkspaceEnv } from "@/core/commands";
import { formatBytes } from "@/core/formatBytes";
import { Button } from "@/ui/button";
import { FileIcon } from "@/ui/file-icon";
import { toast } from "@/ui/toast";
import { Show } from "solid-js";

/** Whether this browser shows a PDF inside a page. */
export function showsPdf(): boolean {
  const agent = navigator.userAgent;
  // Chrome on Android never does, though newer versions say they have a viewer.
  if (/Android/.test(agent) && !/Firefox/.test(agent)) return false;
  // Browsers from before 2023 may not say. The phones among them cannot.
  return navigator.pdfViewerEnabled ?? !/Mobi/.test(agent);
}

/** Stands in for the PDF in a browser that cannot show it in the page. */
export function PdfFile(props: {
  src: string;
  path: string;
  name: string;
  size?: number;
  workspace: WorkspaceEnv | null;
}) {
  const download = async () => {
    try {
      const { downloadPaths } = await import(
        "@/features/web-remote/transfers/download"
      );
      await downloadPaths([props.path], props.workspace ?? undefined);
    } catch (error) {
      toast.error("Download failed", { description: String(error) });
    }
  };
  return (
    <section
      aria-label={props.name}
      class="flex w-full max-w-72 flex-col items-center gap-3 rounded-lg border border-border bg-card p-4 text-center"
    >
      <FileIcon name={props.name} width={32} height={32} />
      <div class="w-full">
        <p class="text-xs font-medium break-words">{props.name}</p>
        <Show when={props.size !== undefined}>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {formatBytes(props.size ?? 0)}
          </p>
        </Show>
      </div>
      <div class="flex gap-2">
        <Button
          as="a"
          href={props.src}
          target="_blank"
          rel="noopener"
          aria-label={`Open ${props.name}`}
        >
          Open
        </Button>
        <Button
          variant="outline"
          aria-label={`Download ${props.name}`}
          onClick={() => void download()}
        >
          Download
        </Button>
      </div>
    </section>
  );
}
