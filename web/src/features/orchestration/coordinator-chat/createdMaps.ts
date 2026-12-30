import type { ChatRecord_Serialize } from "@/core/bindings";
import type { WorkerSession } from "../WorkerPanel";

const ended = ["completed", "failed", "cancelled", "uncertain"];

/** Opens a mind map that a message of this page made. Never one from the saved history. */
export function createdMaps(session: () => WorkerSession | undefined, live: () => boolean) {
  const sent = new Set<string>();
  return {
    sent: (turn: string) => sent.add(turn),
    clear: () => sent.clear(),
    received(records: ChatRecord_Serialize[], revision?: number) {
      for (const { seq, turn, item } of records) {
        const current = session();
        if (item.kind === "mindMap" && turn && current) {
          if (revision !== undefined && seq > revision)
            window.dispatchEvent(new CustomEvent("tyller:mind-map-created", { detail: current.props.worktreeRoot }));
          if (sent.delete(turn))
            void import("./MindMapCard").then(m =>
              m.openCreatedMap(current, item.file, () => live() && session() === current));
        }
        if (turn && item.kind === "turn" && ended.includes(item.state)) sent.delete(turn);
      }
    },
  };
}
