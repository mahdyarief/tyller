import { Button } from "@/ui/button";
import { type ComponentProps, omit } from "solid-js";

type Props = Omit<ComponentProps<typeof Button>, "onClick" | "type"> & {
  /** What the file dialog offers, as in the `accept` of a file input. */
  accept: string;
  /** The name of the hidden input. */
  label: string;
  multiple?: boolean;
  pick: (files: File[]) => void;
};

/** A button that opens the file dialog of the system. */
export function FileButton(props: Props) {
  const rest = omit(props, "accept", "label", "multiple", "pick");
  let picker!: HTMLInputElement;
  return (
    <>
      <input
        ref={picker}
        hidden
        type="file"
        multiple={props.multiple}
        accept={props.accept}
        aria-label={props.label}
        disabled={props.disabled}
        onChange={() => {
          const files = Array.from(picker.files ?? []);
          // The same file can be chosen again.
          picker.value = "";
          if (files.length) props.pick(files);
        }}
      />
      <Button {...rest} onClick={() => picker.click()} />
    </>
  );
}
