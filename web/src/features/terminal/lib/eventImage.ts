/** Read the first image while the paste event still owns its DataTransfer. */
export function eventImage(data?: DataTransfer | null) {
  const file = Array.from(data?.files ?? []).find((file) =>
    file.type.startsWith("image/"),
  );
  if (file) return file;
  return Array.from(data?.items ?? [])
    .find((item) => item.type.startsWith("image/"))
    ?.getAsFile();
}
