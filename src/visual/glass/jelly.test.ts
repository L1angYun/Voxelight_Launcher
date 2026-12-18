import { describe, expect, it } from "vitest";
import { advanceSpring, createSpring, decayDragVelocity, dragStrain, glintTargetAngle, isMoving, keepInside, knobPose, nearestTurn, smoothDragVelocity, strainPose, stretchMatrix } from "./jelly";

function peakOf(framesPerSecond: number): number {
  const spring = createSpring(0);
  spring.goal = 1;
  let peak = 0;
  for (let i = 0; i < framesPerSecond * 4; i += 1) {
    advanceSpring(spring, 1 / framesPerSecond);
    peak = Math.max(peak, spring.position);
  }
  return peak;
}

describe("spring", () => {
  it("settles on its goal with a slight overshoot", () => {
    const spring = createSpring(0);
    spring.goal = 1;
    let peak = 0;
    for (let i = 0; i < 240; i += 1) {
      advanceSpring(spring, 1 / 60);
      peak = Math.max(peak, spring.position);
    }
    expect(peak).toBeGreaterThan(1.03);
    expect(peak).toBeLessThan(1.09);
    expect(spring.position).toBe(1);
    expect(isMoving(spring)).toBe(false);
  });

  it("behaves the same at different frame rates", () => {
    expect(Math.abs(peakOf(30) - peakOf(120))).toBeLessThan(0.01);
  });

  it("keeps its velocity when the goal changes mid-flight", () => {
    const spring = createSpring(0);
    spring.goal = 1;
    for (let i = 0; i < 6; i += 1) advanceSpring(spring, 1 / 60);
    const velocity = spring.velocity;
    spring.goal = 0;
    expect(spring.velocity).toBe(velocity);
    expect(velocity).toBeGreaterThan(0);
  });

  it("ignores a non-positive or non-finite frame time", () => {
    const spring = createSpring(0);
    spring.goal = 1;
    advanceSpring(spring, Number.NaN);
    advanceSpring(spring, -1);
    expect(spring.position).toBe(0);
  });

  it("clamps a long frame so a refocused window cannot explode", () => {
    const spring = createSpring(0);
    spring.goal = 1;
    advanceSpring(spring, 5);
    expect(Math.abs(spring.position)).toBeLessThan(2);
  });
});

describe("stretch matrix", () => {
  it("preserves area apart from lift and clamps the stretch", () => {
    const plain = stretchMatrix(0.2, 0.4);
    expect(plain.m11 * plain.m22 - plain.m12 * plain.m12).toBeCloseTo(1, 6);
    const lifted = stretchMatrix(0.2, 0.4, 1.1);
    expect(lifted.m11 * lifted.m22 - lifted.m12 * lifted.m12).toBeCloseTo(1.21, 6);
    expect(stretchMatrix(5, 0).m11).toBeCloseTo(1.34, 6);
    expect(stretchMatrix(-5, 0).m11).toBeCloseTo(0.8, 6);
  });

  it("stretches along the heading and compresses across it", () => {
    const vertical = stretchMatrix(0.3, Math.PI / 2);
    expect(vertical.m22).toBeGreaterThan(1);
    expect(vertical.m11).toBeLessThan(1);
  });
});

describe("knob pose and drag bounds", () => {
  it("never lets a stretched knob leave the rail", () => {
    const pose = knobPose(0, 30, 30, 1, 0.5);
    expect(pose.scaleX).toBeLessThanOrEqual(1.18);
    expect(pose.scaleX * pose.scaleY).toBeCloseTo(1, 6);
    expect(pose.offset).toBeGreaterThanOrEqual(((pose.scaleX - 1) * 30) / 2);
  });

  it("keeps a dragged box 16px inside the viewport", () => {
    const box = { left: 0, right: 100, top: 0, bottom: 50 };
    const result = keepInside(-500, 900, box, { width: 400, height: 300 });
    expect(result.x).toBe(16);
    expect(result.y).toBe(300 - 16 - 50);
  });
});

describe("drag strain", () => {
  it("keeps a steady heading through a high-rate mouse's one-pixel steps", () => {
    // 1000 Hz diagonal drag: the steps alternate right and down, one pixel each.
    let velocity = { x: 0, y: 0 };
    const headings: number[] = [];
    for (let i = 0; i < 200; i += 1) {
      velocity = i % 2 === 0 ? smoothDragVelocity(velocity, 1, 0, 1) : smoothDragVelocity(velocity, 0, 1, 1);
      if (i >= 100) headings.push(Math.atan2(velocity.y, velocity.x));
    }
    for (const heading of headings) expect(Math.abs(heading - Math.PI / 4)).toBeLessThan(0.05);
  });

  it("caps the sway of a wide control by how far its ends move", () => {
    const fast = { x: 4000, y: 4000 };
    const pill = strainPose(...Object.values(dragStrain(fast, 240)) as [number, number]);
    const round = strainPose(...Object.values(dragStrain(fast, 44)) as [number, number]);
    expect(pill.amount * 120).toBeLessThanOrEqual(6 + 1e-9);
    expect(round.amount).toBeCloseTo(0.175, 5);
    expect(pill.heading).toBeCloseTo(Math.PI / 4, 5);
  });

  it("turns through rest instead of flipping its tilt", () => {
    // A right-then-down turn: the halfway strain is smaller than either end,
    // so the axis swings through a calm shape rather than jumping 90 degrees.
    const right = dragStrain({ x: 1200, y: 0 }, 44);
    const down = dragStrain({ x: 0, y: 1200 }, 44);
    const halfway = strainPose((right.x + down.x) / 2, (right.y + down.y) / 2);
    expect(halfway.amount).toBeLessThan(strainPose(right.x, right.y).amount);
  });

  it("lets a held pointer's drag fade once it stops", () => {
    expect(Math.hypot(...Object.values(decayDragVelocity({ x: 900, y: 0 }, 0.4)) as [number, number])).toBeLessThan(10);
    expect(dragStrain({ x: 10, y: 0 }, 44)).toEqual({ x: 0, y: 0 });
  });
});

describe("pointer glint", () => {
  // A wide card, like a launcher row: 600 by 120 at (100, 100).
  const rect = { left: 100, top: 100, width: 600, height: 120 };
  // The glint gradient's bright end at rest, in the card's own box units.
  const REST = Math.atan2(-1.16, -0.76);

  /** Where the bright end points after the glint turns, in box units, as an angle. */
  function brightDirection(source: { x: number; y: number }): number {
    return REST + (glintTargetAngle(source, rect) * Math.PI) / 180;
  }

  function pointerDirection(source: { x: number; y: number }): number {
    return Math.atan2((source.y - 160) / rect.height, (source.x - 400) / rect.width);
  }

  function turnBetween(a: number, b: number): number {
    return Math.abs(Math.atan2(Math.sin(a - b), Math.cos(a - b))) * (180 / Math.PI);
  }

  it("rests on its top-left light when no pointer is near", () => {
    expect(glintTargetAngle(null, rect)).toBe(0);
    expect(glintTargetAngle({ x: 1200, y: 600 }, rect)).toBe(0);
  });

  it("lights every corner and side the pointer is over, the bottom right too", () => {
    const corners = [
      { x: 690, y: 210 }, // bottom right
      { x: 110, y: 210 }, // bottom left
      { x: 690, y: 110 }, // top right
      { x: 110, y: 110 }, // top left
      { x: 400, y: 215 }, // bottom edge
      { x: 695, y: 160 }, // right edge
    ];
    for (const source of corners) {
      expect(turnBetween(brightDirection(source), pointerDirection(source)), JSON.stringify(source)).toBeLessThan(1);
    }
  });

  it("turns smoothly as the pointer circles the card just outside it", () => {
    let previous: number | null = null;
    for (let step = 0; step <= 720; step += 1) {
      const angle = (step / 720) * Math.PI * 2;
      const source = { x: 400 + Math.cos(angle) * 340, y: 160 + Math.sin(angle) * 100 };
      const direction = brightDirection(source);
      if (previous !== null) expect(turnBetween(direction, previous), `step ${step}`).toBeLessThan(6);
      previous = direction;
    }
  });

  it("takes the short way round when the pointer crosses behind the light", () => {
    expect(nearestTurn(-170, 170)).toBeCloseTo(190);
    expect(nearestTurn(170, -170)).toBeCloseTo(-190);
    expect(nearestTurn(30, 400)).toBeCloseTo(390);
    expect(nearestTurn(-20, 10)).toBeCloseTo(-20);
  });
});
