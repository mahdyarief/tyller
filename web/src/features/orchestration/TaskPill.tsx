export function TaskPill(props: { label: string }) {
  const tone = () => {
    switch (props.label) {
      case "Running":
      case "Starting":
        return "bg-koma-accent/15 text-[color:color-mix(in_srgb,var(--sidebar-ring)_45%,var(--foreground))]";
      case "Question":
      case "Needs you":
      case "Needs check":
      case "Waiting for approval":
      case "Waiting for input":
        return "bg-amber-500/15 text-amber-900 dark:text-amber-200";
      case "Failed":
      case "Ended":
        return "bg-destructive/15 text-[color:color-mix(in_srgb,var(--destructive)_40%,var(--foreground))]";
      default:
        return "bg-koma-hover text-koma-fg";
    }
  };
  return (
    <span class={`inline-block rounded-full px-2 py-0.5 text-[11px] font-medium whitespace-nowrap ${tone()}`}>
      {props.label}
    </span>
  );
}
