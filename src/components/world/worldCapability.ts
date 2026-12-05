// SPDX-License-Identifier: GPL-3.0-only
//
// One world-capability result (DL-10, G5a). The world creates the only WebGL2
// context the shell owns for the scene; the glass capability probe reads this
// store instead of creating another context once the result is known. Context
// loss and restoration are published through the same store so the glass
// fallback and any future consumer observe the same transition.
//
// `webgl2` and `hardware` stay null until the world has tried to create its
// renderer: null means "not known yet", never "unsupported".
import { useSyncExternalStore } from "react";
import { setWorldCapabilitySource } from "../../visual/glass/capability";

export interface WorldCapabilitySnapshot {
  /** Null until the world has attempted a context, then true or false. */
  readonly webgl2: boolean | null;
  /** A hardware-backed context was created; null until the attempt. */
  readonly hardware: boolean | null;
  readonly floatTargets: boolean;
  readonly contextLost: boolean;
  /** The world renderer can submit frames (false in Lite or after a failure). */
  readonly rendererAvailable: boolean;
  readonly revision: number;
}

const INITIAL: WorldCapabilitySnapshot = {
  webgl2: null,
  hardware: null,
  floatTargets: false,
  contextLost: false,
  rendererAvailable: false,
  revision: 0,
};

let snapshot: WorldCapabilitySnapshot = INITIAL;
const listeners = new Set<() => void>();
let sourceConnected = false;

function emit(): void {
  for (const listener of [...listeners]) listener();
}

/**
 * Publish a partial capability update. The glass probe reuses this result once
 * the world has a definitive WebGL2 answer; context loss stays a separate flag
 * so a recovered world returns to full glass without a second probe.
 */
export function publishWorldCapability(update: Partial<Omit<WorldCapabilitySnapshot, "revision">>): void {
  const next: WorldCapabilitySnapshot = {
    webgl2: update.webgl2 === undefined ? snapshot.webgl2 : update.webgl2,
    hardware: update.hardware === undefined ? snapshot.hardware : update.hardware,
    floatTargets: update.floatTargets === undefined ? snapshot.floatTargets : update.floatTargets,
    contextLost: update.contextLost === undefined ? snapshot.contextLost : update.contextLost,
    rendererAvailable: update.rendererAvailable === undefined ? snapshot.rendererAvailable : update.rendererAvailable,
    revision: snapshot.revision,
  };
  if (
    next.webgl2 === snapshot.webgl2
    && next.hardware === snapshot.hardware
    && next.floatTargets === snapshot.floatTargets
    && next.contextLost === snapshot.contextLost
    && next.rendererAvailable === snapshot.rendererAvailable
  ) return;
  snapshot = { ...next, revision: snapshot.revision + 1 };
  connectSource();
  emit();
}

function connectSource(): void {
  if (sourceConnected || snapshot.webgl2 === null) return;
  sourceConnected = true;
  setWorldCapabilitySource({
    isWebgl2Available: () => snapshot.webgl2 === true && snapshot.hardware !== false,
    isContextLost: () => snapshot.contextLost,
    subscribe: subscribeWorldCapability,
  });
}

/** Release the glass reuse hook when the world layer unmounts. */
export function disconnectWorldCapability(): void {
  if (!sourceConnected) return;
  sourceConnected = false;
  setWorldCapabilitySource(null);
}

export function getWorldCapability(): WorldCapabilitySnapshot {
  return snapshot;
}

export function subscribeWorldCapability(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** React binding for surfaces that need to react to loss or restoration. */
export function useWorldCapability(): WorldCapabilitySnapshot {
  return useSyncExternalStore(subscribeWorldCapability, getWorldCapability, () => INITIAL);
}

/** Test helper: clear the store and detach the glass reuse hook. */
export function resetWorldCapabilityForTests(): void {
  snapshot = INITIAL;
  disconnectWorldCapability();
  emit();
}
