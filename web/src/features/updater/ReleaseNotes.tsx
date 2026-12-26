import { createMemo, For, Show } from "solid-js";

type Block = { paragraph: string } | { heading?: string; bullets: string[] };

function parseNotes(body: string): Block[] {
  const lines = body.split(/\r\n?|\n/).map((line) => line.trim());
  const blocks: Block[] = [];
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    if (!line) continue;

    if (line.startsWith("- ")) {
      const previous = blocks.at(-1);
      if (previous && "bullets" in previous) {
        previous.bullets.push(line.slice(2));
      } else {
        blocks.push({ bullets: [line.slice(2)] });
      }
    } else if (line.length <= 80 && lines[index + 1]?.startsWith("- ")) {
      blocks.push({ heading: line, bullets: [] });
    } else {
      blocks.push({ paragraph: line });
    }
  }
  return blocks;
}

export function ReleaseNotes(props: { body: string | null }) {
  const blocks = createMemo(() =>
    parseNotes(props.body?.trim() || "A new version is ready to install."),
  );
  return (
    <div class="min-w-0 space-y-4 overflow-y-auto overscroll-contain pr-2 text-xs leading-relaxed text-muted-foreground wrap-anywhere select-text">
      <For each={blocks()}>
        {(block) =>
          "paragraph" in block ? (
            <p>{block.paragraph}</p>
          ) : (
            <div>
              <Show when={block.heading}>
                <h3 class="mb-1 font-semibold text-popover-foreground">
                  {block.heading}
                </h3>
              </Show>
              <ul class="list-disc space-y-1 pl-4">
                <For each={block.bullets}>{(bullet) => <li>{bullet}</li>}</For>
              </ul>
            </div>
          )
        }
      </For>
    </div>
  );
}
