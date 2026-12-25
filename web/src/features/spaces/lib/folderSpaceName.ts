import { IS_WINDOWS } from "@/core/platform";
import { rootName } from "@/features/explorer/tree";

/** The host refuses a longer name from a browser. */
const MAX_LENGTH = 64;

/** The folder's last part, with a number when another Space has that name. */
export function folderSpaceName(
  path: string,
  spaces: readonly { name: string }[],
): string {
  const taken = new Set(spaces.map((space) => space.name));
  const name = [...rootName(path, IS_WINDOWS)];
  for (let number = 1; ; number++) {
    const suffix = number === 1 ? "" : ` ${number}`;
    const free =
      name.slice(0, MAX_LENGTH - suffix.length).join("").trim() + suffix;
    if (!taken.has(free)) return free;
  }
}
