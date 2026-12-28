import type { SpaceMeta_Serialize, SpaceView_Serialize } from "@/core/commands";
import { useTopic } from "@/core/state";
import { Button } from "@/ui/button";
import { AlertDialog } from "@/ui/dialog";
import { untrack } from "solid-js";
import { bringBackSpace, openSpaceInWindow } from "./lib/spaceWindowActions";

export default function MoveSpaceDialog(props: {
  space: SpaceMeta_Serialize;
  spaces: readonly SpaceMeta_Serialize[];
  label: string;
  dismiss(): void;
}) {
  const topic = useTopic(`space:${untrack(() => props.space.id)}`);
  const tabs = () => (topic.value as SpaceView_Serialize | undefined)?.tabs;
  const separate = () =>
    props.label === "main" && (props.space.view ?? "main") === "main";
  const warning = () => {
    const list = tabs();
    if (!list) return "Checking private terminals and unsaved editors…";
    const left = list.flatMap((tab) => {
      if (tab.kind === "terminal" && tab.private)
        return [`Private terminal · ${tab.title}`];
      if (tab.kind === "editor" && tab.dirty)
        return [`Unsaved editor · ${tab.title}`];
      return [];
    });
    return (props.space.view ?? "main") === "main" && left.length
      ? `These tabs will stay in the main window in another Space. ${left.join(", ")}`
      : "This changes the window assigned to the Space. Its terminals keep running.";
  };
  return (
    <AlertDialog
      title={`Move ${props.space.name} to ${separate() ? "a new" : "this"} window?`}
      description={warning()}
      onDismiss={props.dismiss}
    >
      <div class="flex justify-end gap-2">
        <Button variant="outline" onClick={props.dismiss}>
          Cancel
        </Button>
        <Button
          disabled={!tabs()}
          onClick={() => {
            if (separate()) {
              void openSpaceInWindow({
                space: props.space,
                spaces: props.spaces,
                windowLabel: props.label,
              });
            } else {
              void bringBackSpace(props.space, props.label);
            }
            props.dismiss();
          }}
        >
          Move Space
        </Button>
      </div>
    </AlertDialog>
  );
}
