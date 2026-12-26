export function PreviewMessage(props: { children: any }) {
  return (
    <div class="flex h-full items-center justify-center px-6 text-center text-xs text-muted-foreground">
      {props.children}
    </div>
  );
}
