import { commands, type FolderSize, type WorkspaceEnv } from "@/core/commands";
import { explorerFolder } from "@/features/explorer/lib/explorerFolder";
import {
  createEffect,
  createMemo,
  createSignal,
  Loading,
  lazy,
  onCleanup,
  Show,
} from "solid-js";
import {
  FOLDER_SIZE_TTL_MS,
  RESOURCE_POLL_MS,
  type ResourceUsage,
} from "./lib/resourceUsage";
import type { FolderSizeState } from "./ResourceUsageCard";

/** How often a visible window reads the host's resources. */
export { RESOURCE_POLL_MS };

const ResourceUsageView = lazy(() => import("./ResourceUsageCard"), {
  export: "ResourceUsageView",
});
type FolderCache = { at: number; size: FolderSize };
const folderSizes = new Map<string, FolderCache>();
const folderSizesInFlight = new Map<string, Promise<FolderSize>>();

function cachedFolderSize(path: string): FolderSizeState | null {
  const hit = folderSizes.get(path);
  return hit ? { status: "done", size: hit.size } : null;
}

function readFolderSize(path: string): Promise<FolderSize> {
  const hit = folderSizes.get(path);
  if (hit && Date.now() - hit.at < FOLDER_SIZE_TTL_MS)
    return Promise.resolve(hit.size);
  const running = folderSizesInFlight.get(path);
  if (running) return running;
  const next = commands
    .sysFolderSize(path)
    .then((size) => {
      folderSizes.set(path, { at: Date.now(), size });
      return size;
    })
    .finally(() => folderSizesInFlight.delete(path));
  folderSizesInFlight.set(path, next);
  return next;
}

/**
 * Host CPU and memory in the status bar. On `/app` the reading comes through
 * the relay, so it is the host's, not the browser's. It polls only while the
 * window is visible, and hides itself when the host cannot report.
 */
export function ResourceUsagePill(props: {
  folder?: string | null;
  environment?: WorkspaceEnv | null;
  compact?: boolean;
}) {
  const [usage, setUsage] = createSignal<ResourceUsage | null>(null);
  const [open, setOpen] = createSignal(false);
  const [folderSize, setFolderSize] = createSignal<FolderSizeState | null>(
    null,
  );
  const envKind = () => props.environment?.kind ?? "local";
  const folder = createMemo(() =>
    envKind() === "local" ? (explorerFolder() ?? props.folder ?? null) : null,
  );
  const folderNote = createMemo(() =>
    props.folder && envKind() !== "local"
      ? `Folder storage is shown for local workspaces, not ${envKind().toUpperCase()}.`
      : null,
  );

  createEffect(
    () => [open(), folder()] as const,
    ([isOpen, path]) => {
      if (!isOpen || !path) return;
      let cancelled = false;
      setFolderSize(cachedFolderSize(path) ?? { status: "counting" });
      void readFolderSize(path).then(
        (size) => {
          if (!cancelled) setFolderSize({ status: "done", size });
        },
        () => {
          if (!cancelled) setFolderSize({ status: "failed" });
        },
      );
      onCleanup(() => {
        cancelled = true;
      });
    },
  );

  // Clear folder size when folder changes while closed.
  createEffect(
    () => [folder(), open()] as const,
    ([path, isOpen]) => {
      if (!isOpen) setFolderSize(null);
      void path;
    },
  );

  createEffect(
    () => undefined,
    () => {
      let cancelled = false;
      let timer: ReturnType<typeof setTimeout> | undefined;
      let generation = 0;

      const read = async () => {
        timer = undefined;
        const gen = ++generation;
        if (
          typeof document !== "undefined" &&
          document.visibilityState === "visible"
        ) {
          try {
            const next = await commands.sysResourceUsage();
            if (!cancelled && gen === generation)
              setUsage(next as ResourceUsage);
          } catch {
            if (!cancelled && gen === generation) setUsage(null);
          }
        }
        if (!cancelled) timer = setTimeout(() => void read(), RESOURCE_POLL_MS);
      };

      const onVisible = () => {
        if (
          typeof document === "undefined" ||
          document.visibilityState !== "visible" ||
          cancelled
        )
          return;
        if (timer !== undefined) clearTimeout(timer);
        void read();
      };

      void read();
      if (typeof document !== "undefined")
        document.addEventListener("visibilitychange", onVisible);
      onCleanup(() => {
        cancelled = true;
        generation++;
        if (timer !== undefined) clearTimeout(timer);
        if (typeof document !== "undefined")
          document.removeEventListener("visibilitychange", onVisible);
      });
    },
  );

  return (
    <Show when={usage()}>
      {(u) => (
        <Loading>
          <ResourceUsageView
            usage={u()}
            folder={folder()}
            folderSize={folderSize()}
            folderNote={folderNote()}
            compact={props.compact}
            open={open()}
            onOpenChange={setOpen}
          />
        </Loading>
      )}
    </Show>
  );
}
