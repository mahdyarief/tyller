import { Button } from "@/ui/button";

export const cleanupDay = (at: number) =>
  new Date(at).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });

/** Announces the first automatic cleanup, while the person can still act. */
export function CleanupNotice(props: { at: number; names?: string; review: () => void }) {
  return (
    <div role="status" class="flex min-w-0 items-center gap-2 text-koma-dim">
      <span class="min-w-0 flex-1 break-words">
        Tasks finished more than 90 days ago{props.names ? ` in ${props.names}` : ""} will be
        removed from {cleanupDay(props.at)}.
      </span>
      <Button size="sm" variant="ghost" onClick={() => props.review()}>
        Review
      </Button>
    </div>
  );
}
