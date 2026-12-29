import { FileButton } from "@/ui/file-button";
import { Icon } from "@/ui/icon";
import { PlusSignIcon } from "@hugeicons/core-free-icons";

export function ImageFilePicker(props: {
  disabled: boolean;
  add: (files: File[]) => void;
}) {
  return (
    <FileButton
      accept="image/png,image/jpeg,image/webp"
      label="Choose images"
      multiple
      pick={(files) => props.add(files)}
      variant="ghost"
      size="icon"
      class="max-sm:size-11 pointer-coarse:size-11"
      data-image-picker=""
      aria-label="Add image"
      title="Add image"
      disabled={props.disabled}
    >
      <Icon icon={PlusSignIcon} aria-hidden="true" />
    </FileButton>
  );
}
