import { CopyButton } from "@/ui/copy-button";
import { render } from "@solidjs/web";
import { type Owner, runWithOwner, Show } from "solid-js";

/** A full commit hash, or a path with at least four parts. Not a part of a web address or of an id. */
const REF = /(?<![\w/:.-])(?:~?(?:\/[\w.@+-]+){3,}\/[\w.@+-]*\w\/?|(?=\d*[a-f])(?=[a-f]*\d)[0-9a-f]{12,64})(?![\w/-])/g;

const short = (ref: string) =>
  ref.includes("/") ? `…/${ref.split("/").filter(Boolean).slice(-2).join("/")}` : ref.slice(0, 7);

/** A path of a file: short when it is long, and then it copies the whole. */
export function PathText(props: { path: string }) {
  const long = () => props.path.replace(REF, "") === "";
  return (
    <Show when={long()} fallback={<code class="min-w-0 break-all text-koma-dim">{props.path}</code>}>
      <CopyButton text={props.path} short={short(props.path)} />
    </Show>
  );
}

/** Makes the long hashes and paths of a formatted text short. A press copies the whole. */
export function shortenRefs(box: HTMLElement, owner: Owner | null) {
  const texts: Text[] = [];
  const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const text = walk.currentNode as Text;
    if (!text.parentElement?.closest("pre, a")) texts.push(text);
  }
  const ends: (() => void)[] = [];
  for (const node of texts) {
    // From the end, so that the places of the others stay right.
    for (const match of [...node.data.matchAll(REF)].reverse()) {
      const rest = node.splitText(match.index);
      rest.data = rest.data.slice(match[0].length);
      const place = document.createElement("span");
      rest.before(place);
      ends.push(runWithOwner(owner, () => render(() => <CopyButton text={match[0]} short={short(match[0])} />, place)));
    }
  }
  return () => {
    for (const end of ends) end();
  };
}
