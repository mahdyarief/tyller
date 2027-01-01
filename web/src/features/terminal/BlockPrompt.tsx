import {
  commands,
  type Settings_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { IS_MAC, IS_WINDOWS } from "@/core/platform";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { completeShellPath } from "@/features/terminal/block/lib/completeShellPath";
import type { BlockMode } from "@/features/terminal/block/lib/modeMachine";
import {
  createShellEditor,
  shellPlaceholder,
} from "@/features/terminal/block/lib/shellEditorCore";
import { shellPasteChange } from "@/features/terminal/block/lib/shellPaste";
import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import {
  copyNativeSelectionForLeaf,
  focusGhosttySession,
  ghosttyCwdForLeaf,
  ghosttySelectionForLeaf,
  interruptGhosttySession,
  promptImage,
  queuePromptPaste,
  submitToGhosttySession,
} from "@/features/terminal/ghostty/ghosttySession";
import {
  clipboardShortcut,
  isSmartCopy,
} from "@/features/terminal/ghostty/input/keyRouting";
import {
  hasPendingTerminalCopy,
  type PasteSnapshot,
  terminalPasteSnapshot,
  writeTerminalClipboard,
} from "@/features/terminal/lib/terminalClipboard";
import { toast } from "@/ui/toast";
import {
  interruptRemoteCommand,
  remotePromptImage,
  submitRemoteCommand,
} from "@/web/terminal/remoteFileDrop";
import { runScopeHandlers } from "@codemirror/view";
import {
  createEffect,
  createMemo,
  createSignal,
  onSettled,
  Show,
} from "solid-js";
import { eventImage } from "./lib/eventImage";
import { createTerminalVisualSettings } from "./terminalSettings";

const COMMAND_LIMIT = 2000;

type PromptProps = {
  leafId: number;
  focused: boolean;
  cwd?: string | null;
  environment?: WorkspaceEnv;
};

function ShellEditor(props: PromptProps & { mode: BlockMode }) {
  let parent!: HTMLDivElement;
  let root!: HTMLDivElement;
  const [editor, setEditor] =
    createSignal<ReturnType<typeof createShellEditor>>();
  const { font, themeRevision } = createTerminalVisualSettings(false);
  const settings = useTopic("settings") as { value?: Settings_Serialize };
  const prompt = () => props.mode === "prompt";
  onSettled(() => {
    const leaf = props.leafId;
    const state = ensureGhosttyBlocks(leaf);
    let available = true;
    let pasteRevision = 0;
    let names: string[] = [];
    void commands
      .historyCommands("", COMMAND_LIMIT)
      .then((value) => {
        if (!available) return;
        // A cold history scan can finish after the first command was accepted.
        names = names.length
          ? [...new Set([...names, ...value])].slice(0, COMMAND_LIMIT)
          : value;
      })
      .catch(() => {});
    const activity = (value: string) => {
      if (state.inputActive === !!value.length) return;
      state.inputActive = !!value.length;
      state.changed();
    };
    const handle = createShellEditor({
      parent,
      fontFamily: font().family,
      fontSize: font().size,
      fontWeight: font().weight,
      placeholderText: shellPlaceholder,
      environment: {
        windows: () => IS_WINDOWS && props.environment?.kind === "local",
        paths(token, cwd) {
          if (!cwd) return Promise.resolve(null);
          const env = props.environment;
          const windows = IS_WINDOWS && env?.kind === "local";
          return completeShellPath(
            token,
            cwd,
            windows,
            () => available && props.environment === env,
            (path, hidden) =>
              commands.fsReadDir(path, hidden, null, env ?? null),
          );
        },
      },
      commandNames: () => names,
      getCwd: () =>
        isRemoteWorkspace() ? (props.cwd ?? null) : ghosttyCwdForLeaf(leaf),
      suggest: (line) => commands.historySuggest(line).catch(() => null),
      historyList: (query, limit = 200) =>
        commands.historyList(query, limit).catch(() => []),
      onPasteTargetChange: () => {
        pasteRevision++;
      },
      onChange: activity,
      onSubmit(text) {
        const accepted = isRemoteWorkspace()
          ? (submitRemoteCommand(leaf, text), true)
          : submitToGhosttySession(leaf, text);
        if (!accepted) return false;
        void commands.historyRecord(text).catch(() => {});
        pasteRevision++;
        const first = text.trim().split(/\s+/)[0];
        if (first && !names.includes(first))
          names = [first, ...names.slice(0, COMMAND_LIMIT - 1)];
        return true;
      },
      onInterrupt: () => {
        pasteRevision++;
        if (isRemoteWorkspace()) interruptRemoteCommand(leaf);
        else interruptGhosttySession(leaf);
      },
      onEscape: () => state.controller?.clearSelection() ?? false,
    });
    handle.setValue(state.draft);
    state.focus = () => handle.focus();
    const copyText = (text?: string | null, copied?: () => void) => {
      if (!text) return;
      void writeTerminalClipboard(text).then(copied, () =>
        toast.error("Could not copy terminal selection", {
          id: "terminal-copy",
        }),
      );
    };
    const clearSelections = () => {
      const { main } = handle.view.state.selection;
      handle.view.dispatch({ selection: { anchor: main.head } });
      state.controller?.clearSelection();
      state.model?.setSelection?.(null);
    };
    // Let CodeMirror finish cutting and read the exact payload it wrote.
    // Otherwise an earlier native write can overwrite the browser copy.
    const preserveCopy = (event: ClipboardEvent) => {
      if (!event.defaultPrevented || !hasPendingTerminalCopy()) return;
      copyText(event.clipboardData?.getData("text/plain"));
    };
    // CodeMirror can match Ctrl+Shift+C as Ctrl+C when the layout reports
    // a lowercase key. Handle the terminal copy chord before either keymap.
    // Plain Ctrl+C follows the terminal's smart rule.
    const copyShortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return false;
      const smart = isSmartCopy(event, {
        isMac: IS_MAC,
        smartCopyPaste: () => settings.value?.smartCopyPaste ?? true,
        hasSelection: () =>
          handle.view.state.selection.ranges.some((range) => !range.empty) ||
          Boolean(ghosttySelectionForLeaf(leaf)),
      });
      if (
        !smart &&
        (!event.ctrlKey ||
          !event.shiftKey ||
          clipboardShortcut(event, { isMac: IS_MAC }) !== "copy")
      )
        return false;
      event.preventDefault();
      const copied = smart ? clearSelections : undefined;
      const selected = handle.copySelection();
      if (selected !== null) copyText(selected, copied);
      else if (!copyNativeSelectionForLeaf(leaf, smart))
        copyText(ghosttySelectionForLeaf(leaf), copied);
      return true;
    };
    state.keyDown = (event) => {
      if (copyShortcut(event)) return true;
      handle.focus();
      return runScopeHandlers(handle.view, event, "editor");
    };
    const { view } = handle;
    const deferPaste = (snapshot: PasteSnapshot) => {
      const revision = pasteRevision;
      const { copiedLines } = handle;
      const insert = (text: string) => {
        if (
          available &&
          prompt() &&
          props.focused &&
          view.hasFocus &&
          revision === pasteRevision
        )
          view.dispatch(shellPasteChange(view.state, text, copiedLines), {
            userEvent: "input.paste",
            scrollIntoView: true,
          });
      };
      if (isRemoteWorkspace() && typeof snapshot !== "string") {
        void snapshot.then(text => { if (text) insert(text); });
        return true;
      }
      return queuePromptPaste(leaf, snapshot, insert);
    };
    // The terminal input can own focus after a context click. Transfer it
    // when the user asks to paste, never when a delayed clipboard read ends.
    state.paste = (text, source) => {
      handle.focus();
      if (source !== "type" && deferPaste(text)) return;
      if (typeof text === "string")
        view.dispatch(
          source === "type"
            ? view.state.replaceSelection(text)
            : shellPasteChange(view.state, text, handle.copiedLines),
          {
            userEvent: source === "type" ? "input.type" : "input.paste",
          },
        );
    };
    const copy = (event: ClipboardEvent) => {
      if (
        event.defaultPrevented ||
        handle.view.state.selection.ranges.some((range) => !range.empty)
      )
        return;
      if (copyNativeSelectionForLeaf(leaf)) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      if (!event.clipboardData) return;
      const selection = ghosttySelectionForLeaf(leaf);
      if (selection) {
        event.preventDefault();
        event.clipboardData.setData("text/plain", selection);
      }
    };
    // CodeMirror receives its own paste events when the prompt owns focus.
    const paste = (event: ClipboardEvent) => {
      if (event.defaultPrevented || !prompt()) return;
      const snapshot = terminalPasteSnapshot(
        event.clipboardData?.getData("text/plain"),
      );
      const file = eventImage(event.clipboardData);
      if (file && typeof snapshot === "string") {
        event.preventDefault();
        event.stopImmediatePropagation();
        const read = isRemoteWorkspace() ? remotePromptImage(leaf, file) : promptImage(leaf, file);
        if (read) deferPaste(read);
        return;
      }
      if (snapshot && deferPaste(snapshot)) event.preventDefault();
    };
    const blur = () => {
      pasteRevision++;
    };
    view.contentDOM.addEventListener("paste", paste, true);
    view.contentDOM.addEventListener("blur", blur);
    root.addEventListener("copy", copy, true);
    // Otherwise CodeMirror cuts the entire draft line for an empty selection.
    root.addEventListener("cut", copy, true);
    root.addEventListener("keydown", copyShortcut, true);
    root.addEventListener("copy", preserveCopy);
    root.addEventListener("cut", preserveCopy);
    setEditor(handle);
    return () => {
      available = false;
      root.removeEventListener("cut", preserveCopy);
      root.removeEventListener("copy", preserveCopy);
      root.removeEventListener("keydown", copyShortcut, true);
      root.removeEventListener("cut", copy, true);
      root.removeEventListener("copy", copy, true);
      view.contentDOM.removeEventListener("paste", paste, true);
      view.contentDOM.removeEventListener("blur", blur);
      state.draft = handle.getValue();
      activity(state.draft);
      state.focus = null;
      state.keyDown = null;
      state.paste = null;
      handle.destroy();
    };
  });
  createEffect(
    () => [editor(), prompt(), props.focused] as const,
    ([handle, editable, focused]) => {
      handle?.setEditable(editable);
      if (editable && focused) handle?.focus();
    },
  );
  createEffect(
    () => [editor(), font(), themeRevision()] as const,
    ([handle, font]) => handle?.retheme(font.family, font.size, font.weight),
  );
  return (
    <div
      ref={root}
      class={["flex items-start gap-2", !prompt() && "opacity-45"]}
    >
      <span
        class="select-none pt-px text-primary/80"
        style={{
          "font-family": font().family,
          "font-size": `${font().size}px`,
          "font-weight": font().weight,
          "line-height": 1.5,
        }}
      >
        ❯
      </span>
      <div ref={parent} class="min-w-0 flex-1" />
    </div>
  );
}

function LeafPrompt(props: PromptProps) {
  const [mode, setMode] = createSignal<BlockMode>("plain");
  onSettled(() => {
    const state = ensureGhosttyBlocks(props.leafId);
    const changed = () => setMode(state.getMode());
    changed();
    return state.subscribeMode(changed);
  });
  return (
    <Show
      when={mode() !== "plain"}
      fallback={
        <button
          type="button"
          class="text-xs text-muted-foreground hover:text-foreground"
          onClick={() => {
            if (isRemoteWorkspace()) {
              void import("@/web/terminal/remoteFileDrop").then((mod) =>
                mod.focusRemoteTerminal(props.leafId),
              );
            } else {
              focusGhosttySession(props.leafId);
            }
          }}
        >
          Type directly in the terminal
        </button>
      }
    >
      <ShellEditor {...props} mode={mode()} />
    </Show>
  );
}

export default function BlockPrompt(props: PromptProps) {
  const leaf = createMemo(() => ({ id: props.leafId }));
  return (
    <Show when={leaf()} keyed>
      {(selected) => <LeafPrompt {...props} leafId={selected.id} />}
    </Show>
  );
}
