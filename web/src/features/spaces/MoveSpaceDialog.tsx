import type { SpaceMeta_Serialize } from "@/core/commands";
import { AlertDialog } from "@/ui/dialog";
import { Button } from "@/ui/button";
import { createSignal } from "solid-js";
import { bringBackSpace, describeHost } from "./lib/spaceWindowActions";
import { describeSpaceHost } from "./lib/windows";

export default function MoveSpaceDialog(props: {
  space: SpaceMeta_Serialize;
  label: string;
  /** This page showed it before; without a Space it may also start a new one. */
  create?(): void;
  dismiss(): void;
}) {
  const host = props.space.view ?? "main";
  const [where, setWhere] = createSignal(
    describeSpaceHost(host, [], props.label),
  );
  void describeHost(host, props.label).then(setWhere);
  return (
    <AlertDialog
      title={`${props.space.name} is open ${where()}`}
      description="Want to move it here? It pauses there, and its terminals keep running."
      onDismiss={props.dismiss}
    >
      <div class="flex justify-end gap-2">
        <Button
          variant="outline"
          onClick={() => {
            props.create?.();
            props.dismiss();
          }}
        >
          {props.create ? "New space" : "No"}
        </Button>
        <Button
          onClick={() => {
            void bringBackSpace(props.space, props.label);
            props.dismiss();
          }}
        >
          Yes, move here
        </Button>
      </div>
    </AlertDialog>
  );
}
