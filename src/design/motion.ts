// SPDX-License-Identifier: GPL-3.0-only
export type MotionTier = "full" | "fade" | "none";
export const MOTION = {
  // The light/dark View Transition wave takes slow; ambient is the Lite palette cross-fade.
  // The CSS --duration-* tokens are generated from this table.
  duration: { exit: .08, enter: .18, content: .14, slow: .24, highlight: 1.5, ambient: .45 },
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
    // One continuous shot, from the dim terrain to the live Home. The world is in view from
    // the first frame at dormantOpacity. The 125 Doto dots lift out of it, left to right,
    // and fly up into the word (gather*), each lighting as it lands; the lit word holds.
    // At leaveStartMs the word breaks: each dot drops back down with gravity, left to
    // right, into the ground around the character's island. The first landing (at
    // leaveStartMs + leaveDotMs) sends a light ring out across the terrain over
    // wakeRingMs (on its own clock, so the end of the shot never cuts it), and the world
    // wakes from dormant to full ink over wakeMs. The camera starts `dolly` further out
    // and pushes in from the break to dollyEndMs on one ease-in-out, so it starts and
    // ends at rest and a start-up hold before the break never freezes a moving camera.
    // The character arrives on its lit island, the console rises while the camera
    // settles, and the shot ends at endMs (launch is ready at about 1.9 s).
    restMs: 40, gatherStaggerMs: 260, gatherDotMs: 280,
    dormantMs: 420, dormantOpacity: .24,
    leaveStartMs: 1020, leaveStaggerMs: 160, leaveDotMs: 300,
    wakeMs: 600, wakeRingMs: 1100, dolly: .06, dollyEndMs: 1960,
    worldStartMs: 1020,
    characterStartMs: 1460, characterMs: 300,
    consoleStartMs: 1540, consoleMs: 300,
    endMs: 1960, deadlineMs: 2400, pendingLimitMs: 800, skipMs: 180,
    pitchPx: 11,
  },
  // The new content starts fading in while the old one fades out (80 ms exit), and the old layer
  // unmounts once its fade is done: a short dissolve with no empty capsule and no legible double label.
  launch: { outMs: 90, inAtMs: 50, inMs: 140, igniteMs: 260, startingPulseMs: 1200 },
  // The gate that rises on the island during a launch, and the campfire after a clean
  // exit. A row lands every rowMs and the keystone closes the arch at closeMs; each block
  // is in the air for travelMs before that. The arch is lit by litMs. On handoff it flares
  // and leaves upward over releaseMs, on cancel it falls over fallMs. hurry speeds up a gate
  // whose game window is already there. Returning, embers fall until sparkMs lights the fire,
  // which burns until fireMs and goes out over douseMs. leadMs is the light's way from the
  // last launch step to the island. The launch sounds are cut to the same beats.
  stage: {
    leadMs: 600, travelMs: 260, rowMs: 100, closeMs: 900, litMs: 1240, hurry: 2.2,
    releaseMs: 1500, fallMs: 520, sparkMs: 400, fireMs: 4200, douseMs: 900,
  },
  // Conversation tabs hand over in two separate beats: the old content yields away, then
  // the new content arrives from its side over this short distance.
  conversation: { offsetPx: 14 },
  // A box whose content changes size glides to the new size on MOTION.ease: duration.enter
  // for a change of referencePx, growing with the square root of the distance, never
  // shorter than duration.content nor longer than maxSeconds. Replaced content dissolves
  // on the launch beat inside the glide: the old layer leaves over outMs while the new one
  // fades in from inAtMs over inMs.
  glide: { referencePx: 48, maxSeconds: .32, outMs: 90, inAtMs: 50, inMs: 140 },
  // The combined effect system (round7/R11/effects): sweeps, the completion flight and the nav trail.
  sweepMs: 360,
  flightMs: 420,
  trailCooldownMs: 400,
  trailMaxDots: 10,
  // Deleted rows: a light crosses each in waveMs, the next one rowStepMs later (all within
  // stepsMs), and the pieces it leaves fall for up to pieceMs. Then the places close over closeMs.
  crumble: { waveMs: 300, pieceMs: 520, rowStepMs: 55, stepsMs: 330, closeMs: 260 },
  // restMs/restFadeMs: a free orbit around a resting pointer fades out, so it never
  // sits on screen like a loading spinner; it returns with the next movement.
  cursor: { radiusPx: 18, stiffness: 320, damping: 34, staggerSeconds: .04, lensFadeMs: 120, restMs: 700, restFadeMs: 280, maxElapsedSeconds: .25, settleHeat: .01 },
  ease: [.23, 1, .32, 1] as const,
  easeExit: [.4, 0, 1, 1] as const,
  easeInOut: [.45, 0, .55, 1] as const,
  // Something that crosses a large part of the window (Lumen's sheet to and from full size,
  // a sent message) gathers speed first, so the eye can follow it, then settles.
  easeTravel: [.4, 0, .2, 1] as const,
  // Page changes have depth: the old page recedes a little as it leaves and the
  // new one lands from just in front, on top of the sideways slide.
  page: { enterOffset: 10, exitOffset: 6, enterScale: 1.012, exitScale: .985 },
  overlay: { offset: 8, scale: .98 },
  // insetPx is the host's --space-5 window inset, gapPx the --space-3 it keeps from a dialog's actions.
  toast: { offset: 8, dwellMs: 5000, errorDwellMs: 11000, resumeMs: 1500, insetPx: 24, gapPx: 12 },
  lens: {
    x: { stiffness: 340, damping: 30, pressedDamping: 34 },
    y: { stiffness: 340, damping: 30 },
    press: { stiffness: 310, damping: 18 },
    stretch: { stiffness: 230, damping: 15 },
    bend: { stiffness: 190, damping: 14 },
    settleFrames: 3, navigationFrames: 1,
    maxElapsedSeconds: 1, stallSeconds: .05, substepSeconds: 1 / 120,
    /** The part of its width the lens may still miss when it lights the label under it. */
    coverShare: .1,
    /** How many of its widths a second the lens may still travel then. */
    coverSpeed: 4,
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

/**
 * Groups, cards and their icons gliding to new places in a list: one clock for
 * all of them, or an icon trails its own card. They set off half a fade late,
 * when what a search dropped is already going.
 */
export const LIST_GLIDE = { duration: MOTION.duration.enter, delay: MOTION.duration.exit / 2, ease: MOTION.ease };

export function sectionTransition(tier: MotionTier) {
  return tier === "full"
    ? { type: "spring" as const, ...MOTION.section }
    : { duration: 0 };
}

export function pageVariants(tier: MotionTier, home: boolean) {
  const animated = !home && tier !== "none";
  // Home brings its own arrival, but it leaves like any other page: in place.
  const leaving = tier !== "none";
  // Separate x and scale values: Motion writes transform "none" once both are at
  // rest, and never interpolates a scale towards an "animatable none" of 0.
  const moving = tier === "full" && !home;
  const pose = (offset: number, scale: number) => moving ? { x: offset, scale } : { x: 0, scale: 1 };
  return {
    enter: (direction: number) => ({ opacity: animated ? 0 : 1, ...pose(direction * MOTION.page.enterOffset, MOTION.page.enterScale) }),
    ready: { opacity: 1, x: 0, scale: 1, transition: { duration: animated ? motionDuration(tier, "enter") : 0, ease: MOTION.ease } },
    exit: (direction: number) => ({ opacity: leaving ? 0 : 1, ...pose(-direction * MOTION.page.exitOffset, MOTION.page.exitScale),
      transition: { duration: motionDuration(tier, "exit"), ease: MOTION.easeExit } }),
  };
}
