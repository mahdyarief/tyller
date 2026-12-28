import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ImageAdd01Icon } from "@hugeicons/core-free-icons";

export function ImageFilePicker(props: {
  disabled: boolean;
  add: (files: File[]) => void;
}) {
  let picker!: HTMLInputElement;
  return (
    <>
      <input
        ref={picker}
        hidden
        type="file"
        multiple
        accept="image/png,image/jpeg,image/webp"
        aria-label="Choose images"
        disabled={props.disabled}
        onChange={() => {
          const files = Array.from(picker.files ?? []);
          picker.value = "";
          if (files.length) props.add(files);
        }}
      />
      <Button
        variant="ghost"
        size="icon"
        class="max-sm:size-11 pointer-coarse:size-11"
        data-image-picker=""
        aria-label="Add image"
        title="Add image"
        disabled={props.disabled}
        onClick={() => picker.click()}
      >
        <Icon icon={ImageAdd01Icon} aria-hidden="true" />
      </Button>
    </>
  );
}
