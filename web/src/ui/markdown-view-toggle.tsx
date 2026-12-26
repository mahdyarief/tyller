export type MarkdownViewMode = "rendered" | "split" | "raw" | "markmap";

const LABELS: Record<MarkdownViewMode, string> = {
  rendered: "Rendered",
  markmap: "Mind map",
  split: "Split",
  raw: "Raw",
};

export function MarkdownViewToggle(props: {
  mode: MarkdownViewMode;
  onChange: (mode: MarkdownViewMode) => void;
  split?: boolean;
  mindMap?: boolean;
  renderedDisabled?: boolean;
  renderedHint?: string;
}) {
  const modes = (): MarkdownViewMode[] =>
    props.mindMap
      ? ["rendered", "markmap", "split", "raw"]
      : props.split
        ? ["rendered", "split", "raw"]
        : ["rendered", "raw"];
  return (
    <div
      class={[
        props.mindMap
          ? "m-1 ms-auto max-w-full flex-wrap"
          : "absolute right-3 top-3 z-10",
        "inline-flex items-center gap-0.5 rounded-md border border-border/60 bg-card p-0.5 text-[11px] shadow-sm",
      ]}
    >
      {modes().map((value) => {
        const disabled = () => value === "rendered" && props.renderedDisabled;
        return (
          <button
            type="button"
            onClick={() => props.onChange(value)}
            disabled={disabled()}
            aria-pressed={props.mode === value ? "true" : "false"}
            title={disabled() ? props.renderedHint : undefined}
            class={[
              "rounded-md px-2 py-0.5 transition-colors",
              props.mode === value
                ? "bg-accent text-foreground"
                : "text-muted-foreground hover:text-foreground",
              disabled() &&
                "cursor-not-allowed opacity-40 hover:text-muted-foreground",
            ]
              .filter(Boolean)
              .join(" ")}
          >
            {props.mindMap && value === "rendered" ? "Preview" : LABELS[value]}
          </button>
        );
      })}
    </div>
  );
}
