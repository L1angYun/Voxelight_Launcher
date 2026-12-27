// SPDX-License-Identifier: GPL-3.0-only
// Renderer writes can finish while a leave prompt is open. An attempt
// remembers its starting count so a failure only blocks that attempt.
const writes = new Set<Promise<void>>();
let failures = 0;

// Both native handoffs can fail and return control to the same renderer.
// Keep late provider results in memory until that happens.
let handoff: Promise<void> | undefined;
export const exitHandoff = () => handoff;

export function pauseWrites() {
  // Recheck synchronously in case a layout effect ran after the last guard.
  if (handoff || writes.size) throw new Error("Renderer save in progress");
  let resume!: () => void;
  handoff = new Promise<void>(resolve => { resume = resolve; });
  return () => {
    handoff = undefined;
    resume();
  };
}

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
