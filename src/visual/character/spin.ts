/**
 * Drag-to-turn for the Home character: a yaw offset from the resting pose,
 * driven by the pointer and returned to rest by a critically damped spring.
 */
export const SPIN = {
  /** Radians per CSS pixel dragged: about a half turn across the character column. */
  radPerPx: .011,
  /** Natural frequency of the return spring, rad/s: visually at rest in about 0.7 s. */
  returnRate: 9,
  /** Fastest fling carried into the return, rad/s. */
  maxVelocity: 10,
  /** Holding still this long before letting go means no fling. */
  flingWindowMs: 90,
  /** Below this the pose is indistinguishable from rest (0.03 degrees). */
  restEpsilon: .0005,
} as const;

/** The same angle in (-pi, pi], so the return always takes the short way round. */
export function wrapAngle(angle: number): number {
  return Math.atan2(Math.sin(angle), Math.cos(angle));
}

/**
 * One exact step of a critically damped spring toward zero. Exact, not
 * integrated, so a long frame never overshoots or blows up: the offset and its
 * speed stay continuous from the release to rest.
 */
export function stepSpinReturn(offset: number, velocity: number, dt: number, rate: number = SPIN.returnRate) {
  const step = Math.max(0, dt);
  const decay = Math.exp(-rate * step);
  const carry = velocity + rate * offset;
  return {
    offset: (offset + carry * step) * decay,
    velocity: (velocity - rate * carry * step) * decay,
  };
}

export function spinAtRest(offset: number, velocity: number): boolean {
  return Math.abs(offset) < SPIN.restEpsilon && Math.abs(velocity) < SPIN.restEpsilon * 10;
}
