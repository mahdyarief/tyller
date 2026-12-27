import { commands, renderedWorkspaceStamp } from "@/core/commands";
import { toast } from "@/ui/toast";
import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import {
  canOpenInWindow,
  describeSpaceHost,
  isSpaceWindow,
  pickFallbackSpace,
  planOpenInWindow,
} from "./windows";

type Space = { id: string; name: string; view?: string | null };

export async function describeHost(
  host: string,
  windowLabel: string,
): Promise<string> {
  try {
    const devices = await invoke<{ id: string; name: string }[]>(
      "remote_devices_list",
    );
    return describeSpaceHost(host, devices, windowLabel);
  } catch {
    return describeSpaceHost(host, [], windowLabel);
  }
}

type Transfer = "opening" | "returning";
const [pending, setPending] = createSignal<Record<string, Transfer>>({});
export const transfer = (id: string) => pending()[id];

function begin(id: string, kind: Transfer) {
  setPending((all) => ({ ...all, [id]: kind }));
  const timer = setTimeout(end, 30000);
  function end() {
    clearTimeout(timer);
    setPending(({ [id]: _, ...rest }) => rest);
  }
  return end;
}

export async function bringBackSpace(space: Space, windowLabel: string) {
  if (transfer(space.id)) return;
  const end = begin(space.id, "returning");
  try {
    const stamp = renderedWorkspaceStamp();
    if (!stamp) throw new Error("workspace stamp is not available yet");
    await commands.workspaceSetSpaceView(space.id, windowLabel, stamp);
    toast.dismiss(`space-transfer-${space.id}`);
  } catch (e) {
    toast.error(`Could not bring ${space.name} here`, {
      id: `space-transfer-${space.id}`,
      description: String((e as Error)?.message ?? e),
      action: {
        label: "Retry",
        onClick: () => void bringBackSpace(space, windowLabel),
      },
    });
  } finally {
    end();
  }
}

export async function openSpaceInWindow(args: {
  space: Space;
  spaces: readonly Space[];
  windowLabel: string;
}) {
  const { space, spaces, windowLabel } = args;
  if (transfer(space.id)) return;
  const plan = planOpenInWindow(
    { spaceId: space.id, view: space.view ?? "main" },
    windowLabel,
  );
  if (!plan) return;
  if (plan.kind === "focus") {
    if (!isSpaceWindow(plan.windowLabel)) {
      toast(`${space.name} is shown on another device`, {
        description: "Choose “Move this Space to this window” to reassign it.",
      });
      return;
    }
    try {
      await commands.openSpaceWindow(space.id);
    } catch (e) {
      toast.error(`Could not show ${space.name}'s window`, {
        description: String((e as Error)?.message ?? e),
      });
    }
    return;
  }
  const fallbackSpaceId = pickFallbackSpace(spaces, space.id, windowLabel);
  if (!canOpenInWindow({ fallbackSpaceId })) {
    toast(`${space.name} is this window's only space`, {
      description: "Create another space first: this window needs one to show.",
    });
    return;
  }
  const toastId = `space-transfer-${space.id}`;
  const end = begin(space.id, "opening");
  toast.loading(`Opening ${space.name} in a new window…`, {
    id: toastId,
    description: undefined,
  });
  let moved = false;
  try {
    const stamp = renderedWorkspaceStamp();
    if (!stamp) throw new Error("workspace stamp is not available yet");
    const stayed = await commands.workspaceSetSpaceView(
      space.id,
      plan.to,
      stamp,
    );
    moved = true;
    await commands.openSpaceWindow(space.id);
    toast.success(`${space.name} opened in its own window`, {
      id: toastId,
      description: undefined,
    });
    if (stayed > 0) {
      const name =
        spaces.find((s) => s.id === fallbackSpaceId)?.name ?? "another space";
      toast(`${stayed} tab(s) stayed in ${name}`, {
        description:
          "Private terminals and unsaved editors cannot move between windows.",
      });
    }
  } catch (e) {
    const stamp = renderedWorkspaceStamp();
    if (moved && stamp) {
      await commands
        .workspaceSetSpaceView(space.id, windowLabel, stamp)
        .catch(() => {});
    }
    toast.error("Could not open the space in a new window", {
      id: toastId,
      description: String((e as Error)?.message ?? e),
    });
  } finally {
    end();
  }
}
