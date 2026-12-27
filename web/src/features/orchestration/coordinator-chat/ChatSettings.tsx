import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Popover } from "@/ui/popover";
import { Settings01Icon } from "@hugeicons/core-free-icons";
import { createSignal, Show, type Element } from "solid-js";

export type Controls = (part: "menu" | "advanced" | "rules") => Element;

export function ChatSettings(props: {
  active: boolean;
  memory: () => void;
  controls?: Controls;
  setup?: () => void;
  advanced: () => Element;
}) {
  const [dialog, setDialog] = createSignal(false);
  const item = "w-full justify-start max-sm:min-h-11";
  return (
    <>
      <Popover
        label="Conversation settings"
        align="end"
        class="w-88 max-w-[calc(100vw-1rem)] gap-1 p-3 text-xs"
        initialFocus="button:not(:disabled)"
        trigger={(trigger) => (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="Chat settings"
            title="Conversation settings"
            aria-haspopup="dialog"
            aria-expanded={trigger.open() ? "true" : "false"}
            aria-controls={trigger.open() ? trigger.id : undefined}
            onClick={trigger.toggle}
          >
            <Icon icon={Settings01Icon} size={16} />
          </Button>
        )}
      >
        {(close) => (
          <>
            <Button
              variant="ghost"
              class={item}
              disabled={!props.active}
              onClick={() => {
                close();
                props.memory();
              }}
            >
              Memory
            </Button>
            <Show when={props.setup} fallback={props.controls?.("menu")}>
              <Button
                variant="ghost"
                class={item}
                onClick={() => {
                  close();
                  props.setup?.();
                }}
              >
                Worker approval
              </Button>
              {props.controls?.("rules")}
            </Show>
            <Button
              variant="ghost"
              class={item}
              onClick={() => {
                close();
                setDialog(true);
              }}
            >
              Advanced…
            </Button>
          </>
        )}
      </Popover>
      <Show when={dialog()}>
        <Dialog
          title="Advanced"
          onDismiss={() => setDialog(false)}
          showCloseButton
        >
          <div class="flex min-w-0 flex-col gap-4 text-xs">
            {props.advanced()}
            {props.controls?.("advanced")}
          </div>
        </Dialog>
      </Show>
    </>
  );
}
