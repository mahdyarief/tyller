import { canOptOutOfClosePrompt } from "@/app/close";
import { commands, type ClosePlan } from "@/core/commands";
import { useTopic } from "@/core/state";

import { isRemoteRuntime } from "@/lib/remoteRuntime";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { AlertDialog } from "@/ui/dialog";
import { Label } from "@/ui/label";
import { createSignal, createUniqueId, Show } from "solid-js";

type TabTitle = { id: number; title: string };
type Props = {
  plan: ClosePlan | null;
  tabs: readonly TabTitle[];
  spaces?: readonly { id: string; name: string }[];
  onConfirm: (optOut: boolean) => Promise<void>;
  onCancel: () => void;
};

function appCloseMessage(plan: ClosePlan, hosted: boolean): string {
  const dirty = plan.dirtyTabIds.length;
  const unsaved =
    dirty === 1
      ? "1 file has unsaved changes"
      : `${dirty} files have unsaved changes`;
  const process = hosted
    ? "A process is still running. It keeps running in the background after Tyller quits."
    : "A process is still running. Quitting will terminate it.";
  if (dirty > 0 && plan.busyLeafIds.length > 0) {
    return `${process} ${unsaved.charAt(0).toUpperCase()}${unsaved.slice(1)}; quitting will discard the changes.`;
  }
  if (dirty > 0) {
    return `${unsaved.charAt(0).toUpperCase()}${unsaved.slice(1)}. Quitting will discard them.`;
  }
  return process;
}

function describe(
  plan: ClosePlan,
  tabs: readonly TabTitle[],
  hosted: boolean,
  spaces: Props["spaces"],
) {
  const dirty = plan.dirtyTabIds.length;
  const busy = plan.busyLeafIds.length;
  const target = plan.target.kind;
  const name = tabs.find((tab) => tab.id === plan.dirtyTabIds[0])?.title;
  const file = name ? `"${name}"` : "This file";
  const unsaved =
    dirty === 1
      ? "1 file has unsaved changes"
      : `${dirty} files have unsaved changes`;
  const close = { action: "Close Anyway" };

  if (plan.target.kind === "space") {
    const { spaceId } = plan.target;
    const open = plan.closeTabIds.length;
    const space = spaces?.find((s) => s.id === spaceId)?.name ?? "This space";
    return {
      title: "Delete Space?",
      action: "Delete",
      message: `"${space}"${open ? ` has ${open === 1 ? "1 open tab" : `${open} open tabs`}. Deleting it closes ${open === 1 ? "it" : "them"} and ends what runs there.` : " will be deleted."}${dirty ? ` ${unsaved[0].toUpperCase()}${unsaved.slice(1)}.` : ""} This permanently deletes this Space’s Coordinator chat and memory. Project files are kept.`,
    };
  }
  if (target === "window") {
    return {
      title: "Quit Tyller?",
      action: "Quit Anyway",
      message: appCloseMessage(plan, hosted),
    };
  }
  if (target === "deletedPaths") {
    return {
      ...close,
      title: "Unsaved Changes",
      message:
        dirty === 1
          ? `${file} has unsaved changes. The file has been deleted. Close anyway?`
          : `${unsaved}. They have been deleted. Close all anyway?`,
    };
  }
  if (target === "tabsToRight" || target === "otherTabs") {
    const right = target === "tabsToRight";
    const title = right ? "Close Tabs to the Right" : "Close Other Tabs";
    const busyText =
      busy === 1 ? "a process is running" : `${busy} processes are running`;
    const dirtyText =
      dirty === 1
        ? "1 tab has unsaved changes"
        : `${dirty} tabs have unsaved changes`;
    const processes = busy === 1 ? "process" : "processes";
    const place = right
      ? busy === 1
        ? "a tab to the right"
        : "tabs to the right"
      : busy === 1
        ? "another tab"
        : "other tabs";
    const message =
      !dirty && !busy
        ? right
          ? "Close all tabs to the right?"
          : "Close all other tabs?"
        : dirty && busy
          ? `${dirtyText} and ${busyText}. Closing will discard the changes and terminate the ${processes}. Close anyway?`
          : dirty === 1
            ? `${name ? `${file} has unsaved changes` : dirtyText}. Close it anyway?`
            : dirty
              ? `${dirtyText}. Closing will discard them. Close anyway?`
              : `${busy === 1 ? "A process is running" : busyText} in ${place}. Closing will terminate ${busy === 1 ? "it" : "them"}. Close anyway?`;
    return { ...close, title, message };
  }
  const all = plan.closeTabIds.length;
  if (target === "group" && all > 1 && (dirty || busy)) {
    const files = dirty
      ? ` ${unsaved[0].toUpperCase()}${unsaved.slice(1)}, which will be lost.`
      : "";
    return {
      ...close,
      title: `Close All ${all} Tabs?`,
      message: `This closes every tab of this main tab${busy ? " and ends what still runs there" : ""}.${files}`,
    };
  }
  if (dirty) {
    return {
      ...close,
      title: "Unsaved Changes",
      message: `${file} has unsaved changes. Close anyway?`,
    };
  }
  if (!busy) {
    return {
      ...close,
      title: target === "leaf" ? "Close Pane?" : "Close Tab?",
      message:
        target === "leaf"
          ? "This will close the pane."
          : "This will close the tab.",
    };
  }
  return {
    ...close,
    title: "Close Terminal?",
    message:
      target === "leaf"
        ? "A process is running. Closing this pane will terminate it."
        : "A process is running. Closing this tab will terminate it.",
  };
}

async function persistOptOut(): Promise<void> {
  try {
    await commands.settingsUpdate({ confirmCloseRunningTerminal: false }, true);
  } catch (e) {
    console.error("close-confirmation opt-out failed", e);
  }
}

export function Prompt(props: Omit<Props, "plan"> & { plan: ClosePlan }) {
  const [optOut, setOptOut] = createSignal(false);
  const [stopHosted, setStopHosted] = createSignal(false);
  const id = createUniqueId();
  const stopId = createUniqueId();
  const topic = useTopic("settings") as
    | { value?: { terminalHost?: boolean } }
    | undefined;
  const terminalHost = () => topic?.value?.terminalHost ?? false;
  const description = () => describe(props.plan, props.tabs, terminalHost(), props.spaces);
  const eligible = () => canOptOutOfClosePrompt(props.plan);
  const canStopHosted = () =>
    !isRemoteRuntime() &&
    terminalHost() &&
    props.plan.target.kind === "window" &&
    props.plan.busyLeafIds.length > 0;
  // The pref write has to land before the window closes, or quitting drops it.
  const confirm = async () => {
    const optOutValue = eligible() && optOut();
    const stop = canStopHosted() && stopHosted();
    setOptOut(false);
    setStopHosted(false);
    if (optOutValue) await persistOptOut();
    if (stop) {
      const { hostStopAll } = await import("@/features/terminal/lib/host");
      await hostStopAll().catch(() => 0);
    }
    await props.onConfirm(false);
  };
  const cancel = () => {
    setOptOut(false);
    setStopHosted(false);
    props.onCancel();
  };
  return (
    <AlertDialog
      title={description().title}
      description={description().message}
      onDismiss={cancel}
    >
      <Show when={canStopHosted()}>
        <div class="-mt-3 flex items-center justify-center gap-2 sm:justify-start">
          <Checkbox
            id={stopId}
            checked={stopHosted()}
            onCheckedChange={setStopHosted}
          />
          <Label
            for={stopId}
            class="font-normal text-[12px] text-muted-foreground"
          >
            Stop background terminals too
          </Label>
        </div>
      </Show>
      <Show when={eligible()}>
        <div class="-mt-3 flex items-center justify-center gap-2 sm:justify-start">
          <Checkbox id={id} checked={optOut()} onCheckedChange={setOptOut} />
          <Label for={id} class="font-normal text-[12px] text-muted-foreground">
            Don't ask again about running processes
          </Label>
        </div>
      </Show>
      <div class="flex justify-end gap-2">
        <Button
          data-dialog-initial-focus
          variant="ghost"
          onClick={() => cancel()}
        >
          Cancel
        </Button>
        <Button onClick={() => void confirm()}>{description().action}</Button>
      </div>
    </AlertDialog>
  );
}

export function CloseDialog(props: Props) {
  return (
    <Show when={props.plan} keyed>
      {(plan) => (
        <Prompt
          plan={plan}
          tabs={props.tabs}
          spaces={props.spaces}
          onConfirm={props.onConfirm}
          onCancel={props.onCancel}
        />
      )}
    </Show>
  );
}
