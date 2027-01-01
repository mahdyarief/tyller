import { Icon } from "@/ui/icon";
import { AppleIcon, WindowsOldIcon } from "@hugeicons/core-free-icons";
// A file, so that its long outline is not part of the startup script.
import linuxUrl from "./linux.svg?no-inline";

export function OsIcon({ os }: { os: string | null }) {
  if (os === "Linux") {
    return (
      <span
        class="size-3 shrink-0 bg-current"
        style={{ mask: `url("${linuxUrl}") center / contain no-repeat` }}
        aria-hidden="true"
      />
    );
  }
  return (
    <Icon
      icon={os === "macOS" ? AppleIcon : WindowsOldIcon}
      size={12}
      strokeWidth={2}
      class="shrink-0"
    />
  );
}
