// SPDX-License-Identifier: GPL-3.0-only
export type MotionTier = "full" | "fade" | "none";
export const MOTION = {
  // themeWave is the light/dark View Transition (the calmer 240 ms wave); ambient is the Lite
  // palette cross-fade. The CSS --duration-* tokens are generated from this table.
  duration: { exit: .08, enter: .18, content: .14, slow: .24, themeWave: .24, highlight: 1.5, ambient: .45 },
  delay: { characterMs: 80, loadingMs: 150, cancelGuardMs: 250, characterIdleMs: 1500 },
  overture: { flashStrength: 1.1, decayMs: 450, maxMs: 1400 },
  world: {
    frontStart: 30, thawMs: 1000, thawMinMs: 300, bandCells: 1.5,
    // The launch frontier eases 0 -> frontStart over this window before progress takes over.
    frontGrowMs: 420,
    // The running flash attacks over 90 ms, then decays with overture.decayMs.
    flashAttackMs: 90,
    // One settle vocabulary for exposure, bloom, runDim, timeScale and the crystal approach:
    // exp rate 2.4/s, 95% landed at 1250 ms.
    settleMs: 1250, settleRate: 2.4,
    // One charge breath matches the console's starting dots pulse, and repeats slowly while
    // the JVM boots so the world never freezes through a long start.
    startingBreathMs: 1200,
  },
  intro: {
    // The word forms by 540 ms, one light sweep runs to 900 ms, the dots leave by 1220 ms, and the
    // world rises only once the last dots are in their final fade. Launch is ready at about 1.4 s.
    restMs: 60, dotMs: 280, formStaggerMs: 200,
    sweepStartMs: 520, sweepMs: 380,
    leaveStartMs: 900, leaveDotMs: 220, leaveStaggerMs: 100,
    worldStartMs: 1170, worldMs: 520, dolly: .03,
    characterStartMs: 1300, characterMs: 240,
    consoleStartMs: 1360, consoleMs: 300, recentDelayMs: 60,
    endMs: 1680, deadlineMs: 2400, pendingLimitMs: 800, skipMs: 180,
    pitchPx: 11, dotPx: 4, restDotPx: 1.6, inkAlpha: .85, accentRest: .6,
  },
  // The new content starts fading in while the old one fades out (80 ms exit), and the old layer
  // unmounts once its fade is done: a short dissolve with no empty capsule and no legible double label.
  launch: { outMs: 90, morphMs: 160, inAtMs: 50, inMs: 140, igniteMs: 260, startingPulseMs: 1200 },
  // The combined effect system (round7/R11/effects): sweeps, the completion flight and the nav trail.
  sweepMs: 360,
  flightMs: 420,
  trailCooldownMs: 400,
  trailMaxDots: 10,
  // restMs/restFadeMs: a free orbit around a resting pointer fades out, so it never
  // sits on screen like a loading spinner; it returns with the next movement.
  cursor: { radiusPx: 18, stiffness: 320, damping: 34, staggerSeconds: .04, lensFadeMs: 120, restMs: 700, restFadeMs: 280, maxElapsedSeconds: .25, settleHeat: .01 },
  ease: [.23, 1, .32, 1] as const,
  easeExit: [.4, 0, 1, 1] as const,
  easeInOut: [.45, 0, .55, 1] as const,
  // Page changes have depth: the old page recedes a little as it leaves and the
  // new one lands from just in front, on top of the sideways slide.
  page: { enterOffset: 10, exitOffset: 6, enterScale: 1.012, exitScale: .985 },
  overlay: { offset: 8, scale: .98, menuOffset: 4, menuScale: .97 },
  toast: { offset: 8, dwellMs: 5000, errorDwellMs: 11000 },
  lens: {
    x: { stiffness: 340, damping: 30, pressedDamping: 34 },
    y: { stiffness: 340, damping: 30 },
    press: { stiffness: 310, damping: 18 },
    stretch: { stiffness: 230, damping: 15 },
    bend: { stiffness: 190, damping: 14 },
    settleFrames: 3, navigationFrames: 1,
    maxElapsedSeconds: 1, substepSeconds: 1 / 120,
  },
  identity: { stiffness: 380, damping: 36 },
  section: { stiffness: 420, damping: 38 },
  camera: { stiffness: 36, damping: 12 },
} as const;

export function resolveMotionTier(input: {
  effects: "full" | "lite"; reducedMotion?: boolean; reducedTransparency?: boolean; highContrast?: boolean;
}): { tier: MotionTier; sceneStatic: boolean } {
  return {
    tier: input.reducedMotion || input.highContrast ? "none" : input.effects === "lite" || input.reducedTransparency ? "fade" : "full",
    sceneStatic: input.effects === "lite" || Boolean(input.reducedMotion || input.highContrast),
  };
}

export function motionDuration(tier: MotionTier, word: keyof typeof MOTION.duration): number {
  return tier === "none" ? 0 : MOTION.duration[word];
}

export function identityTransition(tier: MotionTier) {
  return tier === "full"
    ? { type: "spring" as const, ...MOTION.identity }
    : { duration: motionDuration(tier, "content"), ease: MOTION.ease };
}

export function sectionTransition(tier: MotionTier) {
  return tier === "full"
    ? { type: "spring" as const, ...MOTION.section }
    : { duration: 0 };
}

export function pageVariants(tier: MotionTier, home: boolean) {
  const animated = !home && tier !== "none";
  // Separate x and scale values: Motion writes transform "none" once both are at
  // rest, and never interpolates a scale towards an "animatable none" of 0.
  const moving = tier === "full" && !home;
  const pose = (offset: number, scale: number) => moving ? { x: offset, scale } : { x: 0, scale: 1 };
  return {
    enter: (direction: number) => ({ opacity: animated ? 0 : 1, ...pose(direction * MOTION.page.enterOffset, MOTION.page.enterScale) }),
    ready: { opacity: 1, x: 0, scale: 1, transition: { duration: animated ? motionDuration(tier, "enter") : 0, ease: MOTION.ease } },
    exit: (direction: number) => ({ opacity: animated ? 0 : 1, ...pose(-direction * MOTION.page.exitOffset, MOTION.page.exitScale),
      transition: { duration: animated ? motionDuration(tier, "exit") : 0, ease: MOTION.easeExit } }),
  };
}
