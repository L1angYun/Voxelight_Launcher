// SPDX-License-Identifier: GPL-3.0-only
// Renderer writes can finish while a leave prompt is open. An attempt
// remembers its starting count so a failure only blocks that attempt.
const writes = new Set<Promise<void>>();
let failures = 0;

export const writeFailures = () => failures;

export function trackWrite(write: Promise<void>) {
  writes.add(write);
  const finished = () => { writes.delete(write); };
  void write.then(finished, () => { failures++; finished(); });
  return write;
}

export function pendingWrites() {
  // A guard may probe running() without awaiting the result.
  return writes.size ? Promise.allSettled([...writes]).then(results => results.every(result => result.status === "fulfilled")) : null;
}
