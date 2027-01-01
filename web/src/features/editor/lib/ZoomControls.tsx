export function ZoomControls(props: { zoom: any }) {
  const button = "h-6 min-w-6 rounded-md px-2 transition-colors";
  const idle = "text-muted-foreground hover:text-foreground";
  return (
    <div class="flex shrink-0 items-center gap-0.5">
      <button
        type="button"
        onClick={() => props.zoom.zoomOut()}
        title="Zoom out (Ctrl+scroll or pinch)"
        aria-label="Zoom out"
        class={`${button} ${idle}`}
      >
        −
      </button>
      <button
        type="button"
        onClick={() => props.zoom.actual()}
        title="Show at actual size"
        class={`${button} min-w-12 tabular-nums ${
          !props.zoom.fitted() && props.zoom.scale() === 1
            ? "bg-accent text-foreground"
            : idle
        }`}
      >
        {`${Math.round(props.zoom.scale() * 100)}%`}
      </button>
      <button
        type="button"
        onClick={() => props.zoom.zoomIn()}
        title="Zoom in (Ctrl+scroll or pinch)"
        aria-label="Zoom in"
        class={`${button} ${idle}`}
      >
        +
      </button>
      <button
        type="button"
        onClick={() => props.zoom.fit()}
        title="Fit to the pane"
        aria-pressed={props.zoom.fitted() ? "true" : "false"}
        class={`${button} ${props.zoom.fitted() ? "bg-accent text-foreground" : idle}`}
      >
        Fit
      </button>
    </div>
  );
}