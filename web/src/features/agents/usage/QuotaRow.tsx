import type { ParentProps } from "solid-js";
import { formatDateTime, formatPercent, usedTone } from "./usageDisplay";

/** "5d 14h": the largest two units. */
function duration(ms: number) {
  const minutes = Math.floor(ms / 60_000);
  const hours = Math.floor(minutes / 60);
  const parts =
    hours < 24
      ? [
          [hours, "h"],
          [minutes % 60, "m"],
        ]
      : [
          [Math.floor(hours / 24), "d"],
          [hours % 24, "h"],
        ];
  return parts
    .filter(([n]) => n)
    .map(([n, unit]) => `${n}${unit}`)
    .join(" ");
}

export function since(at: number, now: number) {
  const ago = duration(now - at).split(" ")[0];
  return now > at && ago ? `${ago} ago` : "just now";
}

function reset(at: number | null, now: number) {
  if (at == null || !Number.isFinite(at) || at > 8_640_000_000_000_000)
    return { text: "no reset time" };
  const exact = `resets ${formatDateTime(at)}`;
  if (at <= now) return { text: "reset time passed", exact };
  return { text: `resets in ${duration(at - now) || "<1m"}`, exact };
}

/** The columns of the panel. Every card and list takes them over, so all bars line up. */
export const QUOTA_COLUMNS =
  "grid grid-cols-[fit-content(40%)_minmax(2rem,1fr)_auto_auto] gap-x-2";

/** The rows of one card. */
export function QuotaList(props: ParentProps) {
  return (
    <ul class="col-span-4 grid grid-cols-subgrid items-center gap-y-1!">
      {props.children}
    </ul>
  );
}

/** One quota on one line: name, bar, used, time left. Goes in a `QuotaList`. */
export function QuotaRow(props: {
  label: string;
  usedPercent: number;
  resetsAt: number | null;
  now: number;
}) {
  const used = () =>
    Math.min(
      100,
      Math.max(0, Number.isFinite(props.usedPercent) ? props.usedPercent : 0),
    );
  const tone = () => usedTone(used());
  const left = () => reset(props.resetsAt, props.now);
  return (
    <li
      class="usage-colors col-span-4 grid grid-cols-subgrid items-center tabular-nums"
      title={[
        props.label,
        `${formatPercent(used())}% used`,
        left().exact ?? left().text,
      ].join(", ")}
    >
      <span class="[overflow-wrap:anywhere]">{props.label}</span>
      <span class="h-1.5 bg-koma-border" aria-hidden="true">
        <span
          class={["block h-full bg-current", tone() || "text-koma-accent"]}
          style={{ width: `${used()}%` }}
        />
      </span>
      <span class={`text-right ${tone()}`}>{formatPercent(used())}% used</span>
      <span class="text-koma-dim">
        {left().text}
        <span class="sr-only">{left().exact && `, ${left().exact}`}</span>
      </span>
    </li>
  );
}
