import { Show } from "solid-js";

export function pasteWarning(text: string) {
  const excess = new TextEncoder().encode(text).length - 32768;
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
}) {
  return (
    <Show when={props.issue}>
      {(issue) => (
        <p
          role="alert"
          class="mx-auto w-full max-w-3xl text-xs text-destructive"
        >
          <Show when={issue().limit}>
            <span>Message exceeds 32 KiB.</span>{" "}
          </Show>
          {issue().detail}
        </p>
      )}
    </Show>
  );
}
