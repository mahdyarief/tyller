import { Show } from "solid-js";

export function pasteWarning(text: string, limit = 32768) {
  const excess = new TextEncoder().encode(text).length - limit;
  let controls = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (
      (code < 32 && code !== 9 && code !== 10 && code !== 13) ||
      (code >= 127 && code <= 159)
    )
      controls++;
  }
  if (!controls && excess <= 0) return;
  return {
    limit: excess > 0,
    detail: [
      excess > 0 && `${excess} byte${excess === 1 ? "" : "s"} over`,
      controls &&
        `${controls} unsupported control character${controls === 1 ? "" : "s"}`,
    ]
      .filter(Boolean)
      .join(" · "),
  };
}

export function PasteWarning(props: {
  issue: ReturnType<typeof pasteWarning>;
  limit?: number;
}) {
  return (
    <Show when={props.issue}>
      {(issue) => (
        <p
          role="alert"
          class="mx-auto w-full max-w-3xl text-xs text-destructive"
        >
          <span>{issue().limit && `Message exceeds ${(props.limit ?? 32768) / 1024} KiB.`}</span>{" "}
          {issue().detail}
        </p>
      )}
    </Show>
  );
}
