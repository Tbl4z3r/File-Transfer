// Recovery is local metadata only. A byte counter is never proof of delivery.
export type DeliveryResult = "pending" | "completed" | "unfinished" | "uncertain";
export function sourceStamp<T extends { size_bytes: string; modified: string }>({ size_bytes, modified }: T): { size_bytes: string; modified: string } {
  return { size_bytes, modified };
}
export function retrySources<T>(sources: T[], results: DeliveryResult[], includeUncertain: boolean): T[] {
  return sources.filter((_, index) => results[index] === "unfinished" || (includeUncertain && results[index] === "uncertain"));
}
export function pcResults(previous: DeliveryResult[], transfer: { active: boolean; verified_files: number; error: string | null } | null): DeliveryResult[] {
  const count = transfer?.verified_files;
  const reported = typeof count === "number" && Number.isInteger(count) && count >= 0 && count <= previous.length ? count : 0;
  let observed = 0;
  while (previous[observed] === "completed") observed++;
  const verified = Math.max(reported, observed);
  return previous.map((result, index) => {
    if (result === "completed" || index < verified) return "completed";
    if (!transfer) return "uncertain";
    if (transfer.active) return result;
    // The first file after the verified prefix may already have been published.
    if (transfer.error === "confirmation_uncertain" && index === verified) return "uncertain";
    return result === "uncertain" ? result : "unfinished";
  });
}
type QueueSource = { source: string; file_name: string; size_bytes: string; modified: string; relative_path?: string };
export function retryOperationIndices(original: QueueSource[], requested: QueueSource[], available: QueueSource[]): number[] {
  const remaining = requested.map((source) => original.indexOf(source));
  return available.map((source) => {
    // Resolve only requested occurrences, in order. Identical paths can occupy
    // distinct positions in the approved selection and have different results.
    const position = remaining.findIndex((index) => {
      const expected = original[index];
      return expected && expected.source === source.source && expected.relative_path === source.relative_path &&
        expected.file_name === source.file_name && expected.size_bytes === source.size_bytes && expected.modified === source.modified;
    });
    if (position < 0) throw "source_changed";
    return remaining.splice(position, 1)[0];
  });
}
type QueueDirectory = { source: string; relative_path: string };
type QueueTarget = { sessionId: string; peerId: string; peerName: string; kind?: "pc" };
export function storedSelection(entry: { id: string; sources: QueueSource[]; directories?: QueueDirectory[]; status: string; target: QueueTarget | null; autoOffer?: boolean }): object {
  // Whitelist queue metadata; never retain a link credential or code.
  const target = entry.target;
  return {
    id: entry.id,
    sources: entry.sources.map(({ source, file_name, size_bytes, modified, relative_path }) =>
      ({ source, file_name, size_bytes, modified, ...(relative_path ? { relative_path } : {}) })),
    directories: entry.directories?.map(({ source, relative_path }) => ({ source, relative_path })),
    status: entry.status,
    target: target ? { sessionId: target.sessionId, peerId: target.peerId, peerName: target.peerName,
      ...(target.kind === "pc" ? { kind: "pc" } : {}) } : null,
    autoOffer: entry.autoOffer === true,
  };
}
