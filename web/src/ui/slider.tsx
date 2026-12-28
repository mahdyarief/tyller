import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import styles from "./slider.module.css";

type SliderProps = {
  compact?: boolean;
  label: string;
  value: number;
  revision: number;
  min: number;
  max: number;
  step: number;
  formatValue: (value: number) => string;
  onValueChange: (value: number) => Promise<number>;
};

export function Slider(props: SliderProps) {
  const [pending, setPending] = createSignal<{
    value: number;
    revision?: number;
  }>();
  const value = () => pending()?.value ?? props.value;
  // The native thumb travels one half-thumb in from either edge.
  const position = (fraction: number) =>
    `calc(0.75rem + (100% - 1.5rem) * ${fraction})`;
  const stops = createMemo(() => {
    if (!props.compact) return;
    const steps = Math.round((props.max - props.min) / props.step);
    return Array.from({ length: steps + 1 }, (_, i) =>
      `radial-gradient(circle at ${position(steps ? i / steps : 0.5)} 50%, var(--muted-foreground) 1.25px, transparent 2px)`
    ).join(",");
  });
  let request = 0;
  onCleanup(() => request++);
  createEffect(
    () => {
      const revision = pending()?.revision;
      return revision !== undefined && props.revision >= revision;
    },
    (caughtUp) => {
      if (caughtUp) setPending(undefined);
    },
  );

  const update = (input: HTMLInputElement) => {
    const next = input.valueAsNumber;
    if (!props.compact && next === value()) return;
    const write = ++request;
    setPending({ value: next });
    void props.onValueChange(next).then(
      (revision) => {
        if (request === write) setPending({ value: next, revision });
      },
      () => {
        if (request !== write) return;
        setPending(undefined);
        input.valueAsNumber = props.value;
      },
    );
  };

  return (
    <>
      <div class={props.compact ? "sr-only" : "flex items-center justify-between gap-3 text-muted-foreground"}>
        <span class="text-[11.5px]">{props.label}</span>
        <span class="tabular-nums text-[11px]">
          {props.formatValue(value())}
        </span>
      </div>
      <input
        type="range"
        data-slot="slider"
        class={styles.slider}
        onClick={event => { if (props.compact) update(event.currentTarget); }}
        style={{
          ...(props.compact ? { height: "44px", "min-width": "0", flex: "1" } : {}),
          "--slider-stops": stops(),
          "--slider-fill": position(props.max === props.min ? 0.5 : (value() - props.min) / (props.max - props.min)),
        }}
        aria-label={props.label}
        aria-valuetext={props.formatValue(value())}
        min={props.min}
        max={props.max}
        step={props.step}
        value={value()}
        onInput={(event) => update(event.currentTarget)}
        onKeyDown={(event) => {
          const input = event.currentTarget;
          const steps = event.shiftKey ? 10 : 1;
          switch (event.key) {
            case "ArrowRight":
            case "ArrowUp":
              input.stepUp(steps);
              break;
            case "ArrowLeft":
            case "ArrowDown":
              input.stepDown(steps);
              break;
            case "PageUp":
              input.stepUp(10);
              break;
            case "PageDown":
              input.stepDown(10);
              break;
            case "Home":
              input.valueAsNumber = props.min;
              break;
            case "End":
              input.valueAsNumber = props.max;
              break;
            default:
              return;
          }
          event.preventDefault();
          update(input);
        }}
      />
    </>
  );
}
