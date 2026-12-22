// SPDX-License-Identifier: GPL-3.0-only

/**
 * P28 / FX-11: silent shader prewarm.
 *
 * The world renderer links its six core programs before the first frame, and a
 * lattice Home links the two particle programs on its first frames. Uniform
 * branches (uLight, the launch shock, the crystal morph) never create new
 * programs, so the only shader work a later click can still hit is the
 * particle pair when Home started on the solid material, and the gate that
 * rises on the first launch. This scheduler hands the renderer at most three
 * bounded idle slices once the intro is over, so it can link them ahead of
 * that click. When every program is already linked the renderer answers `done`
 * without touching GL.
 *
 * No context, canvas, render target or draw is created here. The sequence can
 * be cancelled at any time (StrictMode's disposable setup, Lite unload,
 * context loss or unmount).
 */

/** The renderer's prewarm work is split into three independent idle slices. */
export type PsoPrewarmSlice = 0 | 1 | 2;

/**
 * `continue` asks for the next slice, `done` stops the sequence and
 * `unavailable` means this renderer cannot or should not prewarm at all
 * (static tier, Lite, lost context, disposed renderer).
 */
export type PsoPrewarmResult = "continue" | "done" | "unavailable";

export interface PsoPrewarmHost {
  /**
   * Link at most one program for this slice. Implementations must be
   * idempotent: asking for an already-completed slice must not repeat work.
   */
  prewarmSlice(slice: PsoPrewarmSlice): PsoPrewarmResult;
}

export interface PsoPrewarmDeadline {
  readonly didTimeout: boolean;
  timeRemaining(): number;
}

/** Injectable so the schedule is deterministic under vitest and in workers. */
export interface PsoPrewarmTimers {
  requestIdleCallback?: (
    callback: (deadline: PsoPrewarmDeadline) => void,
    options?: { timeout?: number },
  ) => number;
  cancelIdleCallback?: (handle: number) => void;
  setTimeout?: (callback: () => void, delayMs: number) => unknown;
  clearTimeout?: (handle: unknown) => void;
}

export interface PsoPrewarmOptions {
  /** `requestIdleCallback` timeout: a slice is guaranteed within half a second. */
  timeoutMs?: number;
  timers?: PsoPrewarmTimers;
}

const IDLE_SLICES = 3;
const IDLE_TIMEOUT_MS = 500;
const FALLBACK_DELAY_MS = 0;
/** A slice only starts in an idle period with at least this much time left... */
export const PSO_PREWARM_MIN_IDLE_MS = 4;
/** ...unless the callback timed out or it has already waited this many times. */
export const PSO_PREWARM_MAX_DEFERRALS = 8;

function defaultTimers(): PsoPrewarmTimers {
  const timers: PsoPrewarmTimers = {};
  const scope = globalThis;
  if (typeof scope.requestIdleCallback === "function") {
    timers.requestIdleCallback = (callback, options) => scope.requestIdleCallback(callback, options);
  }
  if (typeof scope.cancelIdleCallback === "function") {
    timers.cancelIdleCallback = handle => scope.cancelIdleCallback(handle);
  }
  if (typeof scope.setTimeout === "function") {
    timers.setTimeout = (callback, delayMs) => scope.setTimeout(callback, delayMs);
  }
  if (typeof scope.clearTimeout === "function") {
    timers.clearTimeout = handle => scope.clearTimeout(handle as ReturnType<typeof setTimeout>);
  }
  return timers;
}

function idleTimeLeft(deadline: PsoPrewarmDeadline) {
  try {
    const remaining = deadline.timeRemaining();
    return Number.isFinite(remaining) ? remaining : 0;
  } catch {
    return 0;
  }
}

// One prewarm per live renderer. A duplicate schedule (for example a second
// call from an unchanged effect) receives the existing cancel handle instead of
// queueing another sequence.
const inFlight = new WeakMap<PsoPrewarmHost, () => void>();

/**
 * Queue the idempotent prewarm sequence and return a cancel handle. The caller
 * must invoke it from effect cleanup so no callback survives unmount.
 */
export function schedulePsoPrewarm(host: PsoPrewarmHost, options: PsoPrewarmOptions = {}): () => void {
  const existing = inFlight.get(host);
  if (existing) return existing;

  const timers = options.timers ?? defaultTimers();
  const timeout = Number.isFinite(options.timeoutMs)
    ? Math.max(0, options.timeoutMs!)
    : IDLE_TIMEOUT_MS;
  let slice = 0;
  let deferrals = 0;
  let idleHandle: number | null = null;
  let timeoutHandle: unknown = null;
  let cancelled = false;

  const clearPending = () => {
    if (idleHandle !== null) {
      timers.cancelIdleCallback?.(idleHandle);
      idleHandle = null;
    }
    if (timeoutHandle !== null) {
      timers.clearTimeout?.(timeoutHandle);
      timeoutHandle = null;
    }
  };

  const cancel = () => {
    if (cancelled) return;
    cancelled = true;
    clearPending();
    inFlight.delete(host);
  };

  const fallback = () => {
    if (!timers.setTimeout) {
      cancel();
      return;
    }
    try {
      timeoutHandle = timers.setTimeout(() => run(), FALLBACK_DELAY_MS);
    } catch {
      cancel();
    }
  };

  const schedule = () => {
    if (cancelled) return;
    if (timers.requestIdleCallback) {
      try {
        idleHandle = timers.requestIdleCallback(run, { timeout });
        return;
      } catch {
        idleHandle = null;
      }
    }
    fallback();
  };

  function run(deadline?: PsoPrewarmDeadline) {
    idleHandle = null;
    timeoutHandle = null;
    if (cancelled) return;
    // A short idle period means the frame loop is busy (an intro beat, a page
    // transition): wait for a roomier one instead of stretching this frame.
    if (deadline && !deadline.didTimeout && idleTimeLeft(deadline) < PSO_PREWARM_MIN_IDLE_MS
      && deferrals < PSO_PREWARM_MAX_DEFERRALS) {
      deferrals += 1;
      schedule();
      return;
    }
    deferrals = 0;
    let result: PsoPrewarmResult;
    try {
      result = host.prewarmSlice(slice as PsoPrewarmSlice);
    } catch {
      // Shader prewarm is opportunistic: a failed slice must never break the
      // live renderer, so treat it as a completed sequence.
      result = "done";
    }
    slice += 1;
    if (result !== "continue" || slice >= IDLE_SLICES) {
      cancel();
      return;
    }
    schedule();
  }

  inFlight.set(host, cancel);
  schedule();
  return cancel;
}
