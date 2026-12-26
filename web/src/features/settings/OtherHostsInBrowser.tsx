import { writeClipboardText } from "@/core/textClipboard";
import {
  addOtherHost,
  type OtherHost,
  openOtherHost,
  readOtherHosts,
  removeOtherHost,
  writeOtherHosts,
} from "@/features/web-remote/otherHosts";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { toast } from "@/ui/toast";
import {
  Copy01Icon,
  Delete02Icon,
  LinkSquare02Icon,
} from "@hugeicons/core-free-icons";
import { createSignal, For } from "solid-js";
import { SettingGroup, SettingRow } from "./SettingsForm";
import { RowActions } from "./RowActions";

export function OtherHostsInBrowser() {
  const [hosts, setHosts] = createSignal<OtherHost[]>(readOtherHosts());
  const [address, setAddress] = createSignal("");
  const [label, setLabel] = createSignal("");

  const save = (next: OtherHost[]) => {
    writeOtherHosts(next);
    setHosts(next);
  };
  const add = () => {
    const result = addOtherHost(
      hosts(),
      address(),
      label(),
      window.location.origin,
    );
    if (!result.ok) {
      toast.error(result.error);
      return;
    }
    save(result.hosts);
    setAddress("");
    setLabel("");
  };

  return (
    <SettingGroup
      title="Other Tyller hosts"
      note="Kept in this browser only. Each host pairs separately."
    >
      <For each={hosts()}>
        {(host) => (
          <SettingRow
            label={host.label ?? host.origin}
            description={host.label ? host.origin : undefined}
          >
            <div class="flex items-center gap-2">
              <RowActions
                label={host.label ?? host.origin}
                actions={[
                  {
                    label: "Open",
                    icon: LinkSquare02Icon,
                    select: () => openOtherHost(host.origin),
                  },
                  {
                    label: "Copy address",
                    icon: Copy01Icon,
                    select: () =>
                      void writeClipboardText(host.origin).catch(() =>
                        toast.error("Could not copy"),
                      ),
                  },
                  {
                    label: "Remove",
                    icon: Delete02Icon,
                    destructive: true,
                    select: () => save(removeOtherHost(hosts(), host.origin)),
                  },
                ]}
              >
                <Button
                  variant="outline"
                  onClick={() => openOtherHost(host.origin)}
                >
                  Open
                </Button>
                <Button
                  variant="destructive"
                  onClick={() => save(removeOtherHost(hosts(), host.origin))}
                >
                  Remove
                </Button>
              </RowActions>
            </div>
          </SettingRow>
        )}
      </For>
      <form
        class="flex flex-wrap items-center gap-2 px-3 py-2"
        onSubmit={(event) => {
          event.preventDefault();
          add();
        }}
      >
        <Input
          aria-label="Host address"
          placeholder="https://name.tailnet.ts.net"
          class="min-w-0 flex-1 basis-60"
          value={address()}
          onInput={(e) => setAddress(e.currentTarget.value)}
          onChange={(e) => setAddress(e.currentTarget.value)}
        />
        <Input
          aria-label="Label"
          placeholder="Label (optional)"
          class="min-w-0 flex-1 basis-32"
          value={label()}
          onInput={(e) => setLabel(e.currentTarget.value)}
          onChange={(e) => setLabel(e.currentTarget.value)}
        />
        <Button type="submit" disabled={!address().trim()}>
          Add
        </Button>
      </form>
    </SettingGroup>
  );
}
