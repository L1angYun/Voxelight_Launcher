export interface SpringState {
  position: number;
  goal: number;
  velocity: number;
}

export interface SpringTuning {
  stiffness: number;
  damping: number;
}

export const defaultTuning: SpringTuning = { stiffness: 220, damping: 20 };

const longestFrame = 0.08;
const longestSubstep = 1 / 180;
const restSpeed = 0.025;
const restDistance = 0.005;
const narrowestStretch = -0.2;
const widestStretch = 0.34;

export function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export function createSpring(position = 0): SpringState {
  return { position, goal: position, velocity: 0 };
}

export function isMoving(spring: SpringState): boolean {
  return Math.abs(spring.velocity) > restSpeed || Math.abs(spring.goal - spring.position) > restDistance;
}

export function snapSpring(spring: SpringState, position = spring.goal): void {
  spring.position = position;
  spring.goal = position;
  spring.velocity = 0;
}

export function advanceSpring(spring: SpringState, seconds: number, tuning: SpringTuning = defaultTuning): void {
  const frame = clamp(seconds, 0, longestFrame);
  if (!(frame > 0)) return;
  const steps = Math.max(1, Math.ceil(frame / longestSubstep));
  const h = frame / steps;
  for (let i = 0; i < steps; i += 1) {
    const pull = (spring.goal - spring.position) * tuning.stiffness;
    spring.velocity += (pull - spring.velocity * tuning.damping) * h;
    spring.position += spring.velocity * h;
  }
  if (!isMoving(spring)) snapSpring(spring);
}

export interface StretchMatrix {
  m11: number;
  m12: number;
  m22: number;
  css: string;
}

export function stretchMatrix(amount: number, heading: number, lift = 1): StretchMatrix {
  const along = 1 + clamp(amount, narrowestStretch, widestStretch);
  const across = 1 / along;
  const mean = (along + across) / 2;
  const spread = (along - across) / 2;
  const m11 = (mean + spread * Math.cos(2 * heading)) * lift;
  const m12 = spread * Math.sin(2 * heading) * lift;
  const m22 = (mean - spread * Math.cos(2 * heading)) * lift;
  const css = `matrix(${m11.toFixed(4)}, ${m12.toFixed(4)}, ${m12.toFixed(4)}, ${m22.toFixed(4)}, 0, 0)`;
  return { m11, m12, m22, css };
}

export interface KnobPose {
  scaleX: number;
  scaleY: number;
  offset: number;
}

export function knobPose(offset: number, railLength: number, knobSize: number, pressure = 0, stretch = 0): KnobPose {
  const room = Math.min(0.18, railLength / Math.max(knobSize, 1));
  const scaleX = 1 + clamp(pressure * 0.1 + stretch, 0, room);
  const margin = ((scaleX - 1) * knobSize) / 2;
  return { scaleX, scaleY: 1 / scaleX, offset: clamp(offset, margin, Math.max(margin, railLength - margin)) };
}

export interface Box {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export function keepInside(x: number, y: number, box: Box, viewport: { width: number; height: number }, inset = 16): { x: number; y: number } {
  return {
    x: clamp(x, inset - box.left, viewport.width - inset - box.right),
    y: clamp(y, inset - box.top, viewport.height - inset - box.bottom),
  };
}

/** Mutable wrapper around the functional spring, for components that keep one body per element. */
export class Spring {
  private readonly state: SpringState;

  constructor(position = 0) {
    this.state = createSpring(position);
  }

  get value(): number {
    return this.state.position;
  }

  set value(next: number) {
    this.state.position = next;
  }

  get target(): number {
    return this.state.goal;
  }

  set target(next: number) {
    this.state.goal = next;
  }

  get velocity(): number {
    return this.state.velocity;
  }

  set velocity(next: number) {
    this.state.velocity = next;
  }

  get moving(): boolean {
    return isMoving(this.state);
  }

  step(dt: number, stiffness = defaultTuning.stiffness, damping = defaultTuning.damping): void {
    advanceSpring(this.state, dt, { stiffness, damping });
  }

  snap(position = this.state.goal): void {
    snapSpring(this.state, position);
  }
}

export function jellyMatrix(stretch: number, angle: number, lift = 1): StretchMatrix {
  return stretchMatrix(stretch, angle, lift);
}

/** A dragging pointer's velocity in px/s. */
export interface DragVelocity { x: number; y: number }

/**
 * Folds one pointer step into a velocity smoothed over time. A high-rate mouse
 * reports one-pixel steps a millisecond apart, so the raw step direction jumps
 * between 0, 45 and 90 degrees; smoothing over ~50 ms keeps the heading where
 * the hand is actually going.
 */
export function smoothDragVelocity(previous: DragVelocity, dx: number, dy: number, elapsedMs: number, timeConstantMs = 48): DragVelocity {
  const elapsed = clamp(elapsedMs, 1, 100);
  const weight = 1 - Math.exp(-elapsed / timeConstantMs);
  return {
    x: previous.x + (dx / (elapsed / 1000) - previous.x) * weight,
    y: previous.y + (dy / (elapsed / 1000) - previous.y) * weight,
  };
}

/** A held pointer that stopped moving: its velocity fades instead of holding the last stretch. */
export function decayDragVelocity(velocity: DragVelocity, seconds: number, timeConstantSeconds = 0.08): DragVelocity {
  const keep = Math.exp(-Math.max(0, seconds) / timeConstantSeconds);
  return { x: velocity.x * keep, y: velocity.y * keep };
}

/**
 * The stretch a drag asks for, as a strain vector in double-angle form
 * (amount * cos 2θ, amount * sin 2θ). Springing the two components moves the
 * stretch axis continuously: a turn passes through rest instead of flipping
 * the control from one tilt to the other. The amount is capped so the long
 * side's ends move at most `reachPx`, so a wide pill sways a little where a
 * round button can squash further.
 */
export function dragStrain(velocity: DragVelocity, longSidePx: number, reachPx = 6): { x: number; y: number } {
  const speed = Math.hypot(velocity.x, velocity.y);
  if (speed <= 16) return { x: 0, y: 0 };
  const amount = Math.min((speed / 2400) * 0.7, 0.175, (2 * reachPx) / Math.max(1, longSidePx));
  const heading = Math.atan2(velocity.y, velocity.x);
  return { x: amount * Math.cos(2 * heading), y: amount * Math.sin(2 * heading) };
}

/** Reads a strain vector back as a stretch amount and its heading. */
export function strainPose(x: number, y: number): { amount: number; heading: number } {
  return { amount: Math.hypot(x, y), heading: Math.atan2(y, x) / 2 };
}

const GLINT_BASE_ANGLE_RAD = Math.atan2(-1.16, -0.76);

/** Specular glint rotation toward an active pointer or focus point within radiusPx, clamped to ±maxDeg. */
export function glintTargetAngle(
  source: { x: number; y: number } | null,
  rect: { left: number; top: number; width: number; height: number },
  radiusPx = 240,
  maxDeg = 60,
): number {
  if (!source || rect.width <= 0 || rect.height <= 0 || radiusPx <= 0 || maxDeg <= 0) return 0;
  const edgeX = Math.max(rect.left - source.x, 0, source.x - (rect.left + rect.width));
  const edgeY = Math.max(rect.top - source.y, 0, source.y - (rect.top + rect.height));
  const edgeDist = Math.hypot(edgeX, edgeY);
  if (edgeDist >= radiusPx) return 0;
  const centerX = rect.left + rect.width / 2;
  const centerY = rect.top + rect.height / 2;
  const dx = source.x - centerX;
  const dy = source.y - centerY;
  if (Math.hypot(dx, dy) < 1e-3) return 0;
  const t = 1 - edgeDist / radiusPx;
  const falloff = t * t * (3 - 2 * t);
  const deltaRad = Math.atan2(
    Math.sin(Math.atan2(dy, dx) - GLINT_BASE_ANGLE_RAD),
    Math.cos(Math.atan2(dy, dx) - GLINT_BASE_ANGLE_RAD),
  );
  return clamp(((deltaRad * 180) / Math.PI) * falloff, -maxDeg, maxDeg);
}
