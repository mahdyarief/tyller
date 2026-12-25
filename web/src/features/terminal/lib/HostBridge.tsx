import { commands } from "@/core/commands";
import { isRemoteRuntime } from "@/lib/remoteRuntime";
import { useTopic } from "@/core/state";
import { toast } from "@/ui/toast";
import { createEffect, onCleanup } from "solid-js";
import { listen } from "@tauri-apps/api/event";

export function HostBridge() {
  const remote = isRemoteRuntime();
  const topic = useTopic("settings") as { value?: { terminalHost?: boolean } };
  let applied: boolean | null = null;

  createEffect(
    () => topic.value,
    (value) => {
      if (remote || !value) return;
      const enabled = value.terminalHost ?? false;
      if (applied === enabled) return;
      applied = enabled;
      void commands.hostSetEnabled(enabled).catch((error) => {
        applied = null;
        toast.message("Background terminals are off", {
          description: `${String(error)} Terminals keep running inside Tyller.`,
        });
      });
    },
  );

  if (!remote) {
    const pending = listen<string>("tyller://host-fallback", (event) => {
      toast.message("Terminals are running inside Tyller", {
        description: String(event.payload),
      });
    });
    onCleanup(() => {
      void pending.then((off) => off());
    });
  }

  return null;
}
