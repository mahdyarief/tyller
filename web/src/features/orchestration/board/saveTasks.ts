import { saveText } from "@/lib/saveText";
import { type ExportedSpace, type TransferFormat, writeTasks } from "./transfer";

/** Saves the tasks as one file and says where it is. */
export function saveTasks(format: TransferFormat, spaces: readonly ExportedSpace[]) {
  const at = new Date().toISOString().slice(0, 19).replaceAll(":", "").replace("T", "-");
  return saveText(
    writeTasks(format, spaces),
    `tyller-tasks-${at}.${format}`,
    format === "csv" ? "text/csv" : "application/json",
  );
}
