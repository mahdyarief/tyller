import { type CopyResult, commands } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { type ToastId, toast } from "@/ui/toast";
import type { ExplorerProps } from "./ExplorerTree";
import type { createExplorerState } from "./explorerState";

// Rust keeps one file clipboard per webview, shared across workspace changes.
// Only pastes queued behind a failed copy should skip the old contents.
type CopyFailure = { reason: unknown; reported: boolean };

let pendingFileClipboard: Promise<CopyFailure | undefined> | undefined;

export function createExplorerOperations(props: ExplorerProps, state: ReturnType<typeof createExplorerState>) {
  const { explorer, setSelectWhenListed, keyPath, liveId, reportError, isDirectory, perform, workspace } = state;

  function chooseCopies(result: CopyResult, id: string) {
    if (!explorer.isCurrent(id)) return;
    if (result.failed.length) {
      const { source, message } = result.failed[0];
      toast.error(
        result.created.length
          ? "Some items could not be copied"
          : "Copy failed",
        {
          description: `${source}: ${message}`,
        },
      );
    }
    if (result.created.length) setSelectWhenListed(result.created.map(keyPath));
  }

  function queueFileClipboard(
    action: "copy" | "paste",
    run: (id: string) => Promise<unknown>,
  ) {
    const id = liveId();
    const pasting = action === "paste";
    if (!id || !explorer.isCurrent(id) || (pasting && state.pasteBusy)) return;
    if (pasting) state.pasteBusy = true;
    const previous = pendingFileClipboard;
    const execute = async (): Promise<CopyFailure | undefined> => {
      const failure = previous && (await previous);
      if (pasting && failure) return failure;
      if (!explorer.isCurrent(id))
        return pasting
          ? undefined
          : { reason: "Source workspace changed", reported: false };
      try {
        await run(id);
      } catch (reason) {
        if (!pasting) return { reason, reported: false };
        if (explorer.isCurrent(id))
          reportError(`Paste failed: ${errorMessage(reason)}`);
      }
    };
    const pending = execute();
    pendingFileClipboard = pending;
    void pending.then((failure) => {
      if (pendingFileClipboard === pending) pendingFileClipboard = undefined;
      if (pasting) state.pasteBusy = false;
      if (failure && !failure.reported && explorer.isCurrent(id)) {
        failure.reported = true;
        reportError(`Could not copy files: ${errorMessage(failure.reason)}`);
      }
    });
  }

  function copyFiles(paths: string[]) {
    queueFileClipboard("copy", (id) =>
      commands.explorerClipboardSet(id, paths),
    );
  }

  function paste(directory: string | null) {
    queueFileClipboard("paste", async (id) => {
      if (directory && !isDirectory(directory))
        throw new Error("The destination folder is no longer available");
      const result = await commands.explorerPaste(id, directory);
      if (!explorer.isCurrent(id)) return;
      if (!result.created.length && !result.failed.length)
        toast.message("No files on the clipboard");
      else chooseCopies(result, id);
    });
  }

  function copy(
    sources: string[],
    destination: string,
    renameOnConflict: boolean,
  ) {
    perform(async (id) => {
      chooseCopies(
        await commands.explorerCopy(id, sources, destination, renameOnConflict),
        id,
      );
    }, "Copy failed");
  }

  function replaceConflict(name: string) {
    return new Promise<boolean>((resolve) => {
      let toastId: ToastId;
      let settled = false;
      const finish = (replace: boolean) => {
        if (settled) return;
        settled = true;
        state.cancelConflict = undefined;
        toast.dismiss(toastId);
        resolve(replace);
      };
      state.cancelConflict = () => finish(false);
      toastId = toast.warning(`"${name}" already exists`, {
        duration: Infinity,
        action: { label: "Replace", onClick: () => finish(true) },
        cancel: { label: "Skip", onClick: () => finish(false) },
        onDismiss: () => finish(false),
      });
    });
  }

  function move(sources: string[], hovered: string | null) {
    if (state.moving) return;
    perform(async (id) => {
      state.moving = true;
      let failed = 0;
      try {
        const moves = await commands.explorerPlanMove(
          id,
          sources,
          hovered,
          true,
        );
        for (const item of moves) {
          if (!explorer.isCurrent(id)) break;
          try {
            let result = await commands.explorerMove(
              id,
              item.from,
              item.to,
              null,
            );
            if (result.status === "conflict" && result.replaceable) {
              const allowed = async () => {
                const canReplace = await props.canReplacePath?.(
                  item.to,
                  workspace,
                );
                if (canReplace === false && explorer.isCurrent(id))
                  toast.warning("Close destination before replacing");
                return canReplace !== false;
              };
              if (
                !explorer.isCurrent(id) ||
                !(await allowed()) ||
                !explorer.isCurrent(id)
              )
                continue;
              if (
                !(await replaceConflict(item.name)) ||
                !explorer.isCurrent(id)
              )
                continue;
              if (!(await allowed()) || !explorer.isCurrent(id)) continue;
              result = await commands.explorerMove(
                id,
                item.from,
                item.to,
                result.token,
              );
            }
            if (result.status === "moved")
              props.onPathRenamed?.(item.from, item.to, workspace);
            else failed++;
          } catch {
            failed++;
          }
        }
        if (failed && explorer.isCurrent(id))
          reportError("Some items could not be moved");
      } finally {
        state.moving = false;
      }
    }, "Move failed");
  }
  return {
    copy,
    move,
    copyFiles,
    paste,
  };
}
