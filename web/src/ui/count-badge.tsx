/** A small count on the corner of a header button. The button's name says it in words. */
export function CountBadge(props: { of: number; class: string }) {
  return (
    <span
      aria-hidden="true"
      class={`absolute -right-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-full px-0.5 text-[9px] font-semibold leading-none ${props.class}`}
    >
      {props.of > 9 ? "9+" : props.of}
    </span>
  );
}
