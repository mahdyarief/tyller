import {
  type CloseTarget,
  commands,
  type SpaceMeta_Serialize,
  type SpaceView_Serialize,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import type { TabAgents } from "@/features/tabs";
import { Icon } from "@/ui/icon";
import { toast } from "@/ui/toast";
import { ArrowRight01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  createUniqueId,
  lazy,
  Loading,
  Show,
} from "solid-js";

const MoveSpaceDialog = lazy(() => import("./MoveSpaceDialog"));
const SpaceList = lazy(() => import("@/features/web-remote/panels"), {
  export: "SpaceList",
});

export type SpaceSwitcherProps = {
  open: boolean;
  onOpenChange(open: boolean): void;
  spaces: readonly SpaceMeta_Serialize[];
  windowLabel?: string;
  moveRequest?: string;
  takenSpace?: string;
  clearMoveRequest?(): void;
  activeId: string | null;
  activeView?: SpaceView_Serialize;
  root?: string | null;
  agents?: TabAgents;
  shortcut?: string;
  onClose(target: CloseTarget): void;
};

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const id = createUniqueId();
  const [requested, setRequested] = createSignal<string>();
  const moving = () =>
    props.spaces.find((s) => s.id === (requested() ?? props.moveRequest));
  const current = () =>
    props.spaces.find((space) => space.id === props.activeId);
  let trigger!: HTMLButtonElement;
  const [expanded, setExpanded] = createSignal<ReadonlySet<string>>(new Set());
  createEffect(
    () => (props.open ? props.activeId : null),
    (activeId) => {
      if (activeId)
        setExpanded((previous) =>
          previous.has(activeId) ? previous : new Set(previous).add(activeId),
        );
    },
  );

  function createSpace(like: SpaceMeta_Serialize) {
    void commands
      .workspaceCommand({
        kind: "createSpace",
        name: `Space ${props.spaces.length + 1}`,
        root: like.root ?? props.root ?? null,
        env: like.env,
      })
      .catch((error) => toast.error(errorMessage(error)));
  }

  return (
    <div class="relative shrink-0 max-md:min-w-11 max-md:shrink">
      <Show when={current()}>
        <button
          ref={trigger}
          type="button"
          aria-haspopup="dialog"
          aria-expanded={props.open ? "true" : "false"}
          aria-controls={props.open ? id : undefined}
          title={props.shortcut ? `Spaces · ${props.shortcut}` : "Spaces"}
          data-state={props.open ? "open" : "closed"}
          class="flex h-7 shrink-0 items-center gap-2 rounded-md px-2 max-md:max-w-full max-md:px-1 text-muted-foreground/90 outline-none transition-colors hover:bg-accent hover:text-foreground data-[state=open]:bg-accent data-[state=open]:text-foreground"
          onClick={() => props.onOpenChange(!props.open)}
        >
          <span class="max-w-36 truncate text-xs max-md:max-w-16 font-medium">
            {current()?.name}
          </span>
          <Icon
            icon={ArrowRight01Icon}
            size={14}
            strokeWidth={1.75}
            class="shrink-0 opacity-65 max-md:hidden"
          />
        </button>
        <Show when={props.open}>
          <Loading>
            <SpaceList
              askMove={setRequested}
              id={id}
              trigger={trigger}
              state={props}
              expanded={expanded}
              toggle={(id) =>
                setExpanded((previous) => {
                  const next = new Set(previous);
                  if (!next.delete(id)) next.add(id);
                  return next;
                })
              }
            />
          </Loading>
        </Show>
      </Show>
      <Show when={moving()}>
        {(space) => (
          <Loading>
            <MoveSpaceDialog
              space={space()}
              label={props.windowLabel ?? "main"}
              create={
                space().id === props.takenSpace
                  ? () => createSpace(space())
                  : undefined
              }
              dismiss={() => {
                setRequested(undefined);
                props.clearMoveRequest?.();
              }}
            />
          </Loading>
        )}
      </Show>
    </div>
  );
}
