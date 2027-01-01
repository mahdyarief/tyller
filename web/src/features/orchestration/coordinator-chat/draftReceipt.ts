/** Plain drafts stay plain until a send. Save the retry ID and the words
 * in one Storage write before IPC, including when the reply never arrives. */
export type Submission = {
  text: string;
  request: string;
  generation: number;
  choiceRevision?: number | null;
  images?: string[];
};
export type Recovery = {
  text: string;
  retry?: Submission;
  incomplete?: boolean;
  foreign?: boolean;
};

const tag = "\0tyller.pending.v1:";
const validId = (id: unknown) =>
  typeof id === "string" && /^[0-9a-f]{32}$/.test(id);
const revision = (n: unknown) =>
  typeof n === "number" && Number.isSafeInteger(n) && n >= 0;

export function pendingDraft(
  name: string,
  text: string,
  submission: Submission,
  comment: boolean,
) {
  // Store only the existing safe words. Never add a quote or an upload handle.
  const { request, generation, choiceRevision, images } = submission;
  const plain = comment ? text.trim() : text;
  const exact =
    !images?.length && plain === submission.text && validId(request);
  const receipt = exact ? { request, generation, choiceRevision } : undefined;
  return tag + JSON.stringify({ name, text, receipt });
}

export function recover(
  name: string,
  value: string,
  comment: boolean,
): Recovery {
  if (!value.startsWith(tag)) return { text: value };
  const missing = { text: "", incomplete: true };
  try {
    const data = JSON.parse(value.slice(tag.length));
    if (data?.name !== name) return { ...missing, foreign: true };
    if (typeof data.text !== "string") return missing;
    const { text, receipt } = data;
    if (
      !validId(receipt?.request) ||
      !revision(receipt.generation) ||
      (receipt.choiceRevision != null && !revision(receipt.choiceRevision))
    )
      return { text, incomplete: true };
    const { request, generation, choiceRevision } = receipt;
    return {
      text,
      retry: {
        request,
        generation,
        choiceRevision,
        text: comment ? text.trim() : text,
      },
    };
  } catch {
    return missing;
  }
}
