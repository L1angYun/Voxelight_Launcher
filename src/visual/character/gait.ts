// SPDX-License-Identifier: GPL-3.0-only
import { PlayerAnimation, type PlayerObject } from "skinview3d";

/**
 * The character's walk and sprint: Minecraft's own player gait, run on its 20
 * game ticks a second and interpolated between ticks for every frame.
 *
 * Per tick, as LivingEntity and HumanoidModel do it: the ground speed keeps
 * .546 of itself (block friction .6 x .91) and gains the rest toward the pace;
 * limbSwingAmount closes .4 of its gap to that speed; the limb phase advances
 * by the amount, so cadence and stride grow and shrink together; the legs and
 * arms swing by cos(phase x .6662) times the amount; the arms drift on the
 * tick count alone (bobArms).
 *
 * Departures from the game, for a calm preview: the walk's pace is about 40%
 * of the game's walking speed (legs 0.50 rad over a 1.31 s cycle; the game's
 * 1.21 rad stride read as too big here); the cape trails the speed on a soft
 * spring rather than the cloak's .25-a-tick lag, so it eases into its lift and
 * settles out of it, and it sways lightly on the step rhythm instead of the
 * game's distance-driven flap.
 */
export const GAIT_TICKS_PER_SECOND = 20;
/** A stop eases the last of the wind-down into idle over this long. */
export const GAIT_STOP_MS = 720;
/** skinview3d's resting cape angle, the one idle and the reset pose use. */
export const CAPE_REST = Math.PI * .06;

const GROUND_KEEP = .546;
const LIMB_FOLLOW = .4;
const LIMB_PHASE = .6662;
const LEG_SWING = 1.4;
const ARM_SWING = 1;
/** The cape's spring toward the speed, per tick: pull and damping. Close to
  critical: it settles about 450 ms after a stop with under a degree of dip. */
const CAPE_PULL = .09;
const CAPE_DAMPING = .42;
/** Cape lift per unit of trailing speed: about 33 degrees in the sprint. */
const CAPE_LIFT = .58;
/** Cape sway per unit of stride, twice a stride, trailing the steps. */
const CAPE_SWAY = .07;
const CAPE_SWAY_LAG = 1.1;

export interface GaitSpec {
  /** The pace: the limbSwingAmount the gait settles at (Minecraft sprints at 1). */
  amount: number;
}

export const GAIT = {
  walk: { amount: .36 },
  run: { amount: 1 },
} as const satisfies Record<"walk" | "run", GaitSpec>;

export interface GaitState {
  /** Ground speed, in limbSwingAmount units. */
  speed: number;
  amount: number;
  /** Limb travel: the phase is position x .6662. */
  position: number;
  /** The cape's trailing speed, and how fast it is changing per tick. */
  cape: number;
  capeVelocity: number;
}

export interface GaitSample extends GaitState {
  /** Game ticks since the arms started drifting. */
  age: number;
}

export const STANDING: GaitState = { speed: 0, amount: 0, position: 0, cape: 0, capeVelocity: 0 };

/** One game tick toward the target pace (0 stops). */
export function stepGait(state: GaitState, target: number): GaitState {
  const speed = state.speed * GROUND_KEEP + target * (1 - GROUND_KEEP);
  const amount = state.amount + (speed - state.amount) * LIMB_FOLLOW;
  const capeVelocity = state.capeVelocity + (speed - state.cape) * CAPE_PULL - state.capeVelocity * CAPE_DAMPING;
  return { speed, amount, position: state.position + amount, cape: state.cape + capeVelocity, capeVelocity };
}

const lerp = (from: number, to: number, weight: number) => from + (to - from) * weight;

/** A gait's ticks from its seed, with the pace changes asked of it. */
export class Gait {
  private readonly targets: { tick: number; target: number }[];
  private index = 0;
  private current: GaitState;
  private following: GaitState;

  constructor(readonly spec: GaitSpec, private readonly seed: GaitState = STANDING, private readonly age = 0) {
    this.targets = [{ tick: 0, target: spec.amount }];
    this.current = seed;
    this.following = stepGait(seed, spec.amount);
  }

  private targetAt(tick: number): number {
    let target = this.targets[0].target;
    for (const change of this.targets) if (change.tick <= tick) target = change.target;
    return target;
  }

  private rewind() {
    this.index = 0;
    this.current = this.seed;
    this.following = stepGait(this.seed, this.targetAt(0));
  }

  /** Change pace (0 stops) from the first tick not yet on screen at `ticks`. */
  retarget(target: number, ticks: number) {
    const from = Math.max(0, Math.floor(ticks)) + 1;
    while (this.targets.length > 1 && this.targets.at(-1)!.tick >= from) this.targets.pop();
    this.targets.push({ tick: from, target });
    if (this.index >= from) this.rewind();
  }

  /** The state `ticks` game ticks after the seed, between its two ticks. */
  sample(ticks: number): GaitSample {
    const time = Math.max(0, ticks);
    const tick = Math.floor(time);
    if (tick < this.index) this.rewind();
    while (this.index < tick) {
      this.current = this.following;
      this.index += 1;
      this.following = stepGait(this.current, this.targetAt(this.index));
    }
    const weight = time - tick;
    const { current, following } = this;
    return {
      speed: lerp(current.speed, following.speed, weight),
      amount: lerp(current.amount, following.amount, weight),
      position: lerp(current.position, following.position, weight),
      cape: lerp(current.cape, following.cape, weight),
      capeVelocity: lerp(current.capeVelocity, following.capeVelocity, weight),
      age: this.age + time,
    };
  }
}

/** Write a gait sample on the player: limbs, arm drift and cape; nothing else moves. */
export function poseGait(player: PlayerObject, sample: GaitSample) {
  const phase = sample.position * LIMB_PHASE;
  // A quarter phase on: a gait out of standing steps off from neutral legs.
  const swing = Math.cos(phase + Math.PI / 2);
  const stride = sample.amount;
  const armBob = Math.sin(sample.age * .067) * .05;
  const armSpread = Math.cos(sample.age * .09) * .05 + .05;
  player.skin.leftLeg.rotation.x = -swing * LEG_SWING * stride;
  player.skin.rightLeg.rotation.x = swing * LEG_SWING * stride;
  player.skin.leftArm.rotation.x = swing * ARM_SWING * stride - armBob;
  player.skin.rightArm.rotation.x = -swing * ARM_SWING * stride + armBob;
  // skinview3d's up axis reverses the game's outward z rotation.
  player.skin.leftArm.rotation.z = armSpread;
  player.skin.rightArm.rotation.z = -armSpread;
  player.cape.rotation.x = CAPE_REST + CAPE_LIFT * sample.cape + CAPE_SWAY * stride * Math.sin(2 * phase - CAPE_SWAY_LAG);
}

export class GaitAnimation extends PlayerAnimation {
  constructor(readonly gait: Gait) {
    super();
  }

  protected animate(player: PlayerObject): void {
    poseGait(player, this.gait.sample(this.progress * GAIT_TICKS_PER_SECOND));
  }

  /** The state at a point of this animation's clock, for a gait that takes over from it. */
  handOver(progress = this.progress): { seed: GaitState; age: number } {
    const { age, ...seed } = this.gait.sample(progress * GAIT_TICKS_PER_SECOND);
    return { seed, age };
  }

  /** Change pace (0 stops) from the next tick. */
  retarget(target: number) {
    this.gait.retarget(target, this.progress * GAIT_TICKS_PER_SECOND);
  }
}
