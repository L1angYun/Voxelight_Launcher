// SPDX-License-Identifier: GPL-3.0-only
import { useSyncExternalStore } from "react";
import type { EffectsLevel } from "../../lib/launcher";
import type { IntroStage } from "./introTimeline";
import type { WorldMaterial } from "./types";

export type IntroMode = "cold" | "replay";

export interface IntroStateSnapshot {
  stage: IntroStage;
  mode: IntroMode | null;
}

let snapshot: IntroStateSnapshot = { stage: "off", mode: null };
const listeners = new Set<() => void>();

function syncRootAttributes(next: IntroStateSnapshot) {
  if (typeof document === "undefined") return;
  const html = document.documentElement;
  const on = next.stage !== "off";
  html.dataset.worldIntro = on ? "on" : "off";
  if (on) {
    html.dataset.worldIntroStage = next.stage;
    if (next.mode) html.dataset.worldIntroMode = next.mode;
    else delete html.dataset.worldIntroMode;
  } else {
    delete html.dataset.worldIntroStage;
    delete html.dataset.worldIntroMode;
  }
}

export function publishIntroStage(stage: IntroStage, mode: IntroMode | null = stage === "off" ? null : snapshot.mode) {
  const resolvedMode = stage === "off" ? null : mode;
  if (snapshot.stage === stage && snapshot.mode === resolvedMode) {
    syncRootAttributes(snapshot);
    return;
  }
  snapshot = { stage, mode: resolvedMode };
  syncRootAttributes(snapshot);
  listeners.forEach((listener) => listener());
}

export function getIntroStage(): IntroStateSnapshot {
  return snapshot;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useIntroStage(): IntroStateSnapshot {
  return useSyncExternalStore(subscribe, getIntroStage, getIntroStage);
}

export function predictColdIntroEligible(options: {
  page: "home" | "content" | string;
  effects: EffectsLevel;
  material: WorldMaterial;
  reducedMotion: boolean;
  highContrast: boolean;
  customBackgroundShown: boolean;
  phase?: string;
}): boolean {
  if (options.page !== "home") return false;
  if (options.phase !== undefined && options.phase !== "idle") return false;
  if (options.effects !== "full") return false;
  if (options.material !== "lattice") return false;
  if (options.reducedMotion || options.highContrast) return false;
  if (options.customBackgroundShown) return false;
  return true;
}
