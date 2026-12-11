import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { clamp, decayDragVelocity, dragStrain, jellyMatrix, smoothDragVelocity, Spring, strainPose, type DragVelocity } from "../../visual/glass/jelly";
import { MOTION } from "../../design/motion";

/** Where the press light rises: the pointer, or the middle for a key press. */
function setPressOrigin(element: HTMLElement, clientX?: number, clientY?: number): void {
  const bounds = element.getBoundingClientRect();
  const x = clientX === undefined || !(bounds.width > 0) ? 50 : ((clientX - bounds.left) / bounds.width) * 100;
  const y = clientY === undefined || !(bounds.height > 0) ? 50 : ((clientY - bounds.top) / bounds.height) * 100;
  element.style.setProperty("--jelly-x", `${Math.max(0, Math.min(100, x)).toFixed(1)}%`);
  element.style.setProperty("--jelly-y", `${Math.max(0, Math.min(100, y)).toFixed(1)}%`);
}

function clearTransientJellyProperties(element: HTMLElement): void {
  element.style.removeProperty("--jelly-bend-x");
  element.style.removeProperty("--jelly-bend-y");
  element.style.removeProperty("--jelly-press");
  element.style.removeProperty("--jelly-stretch");
  element.style.removeProperty("--jelly-heading");
  element.style.removeProperty("--jelly-energy");
  element.style.removeProperty("--jelly-glow");
}

export function useJellyControl<T extends HTMLElement>(staticMotion: boolean) {
  const ref = useRef<T>(null);
  const frame = useRef<number | null>(null);
  const previousTime = useRef(0);
  const previousPointer = useRef({ x: 0, y: 0, time: 0 });
  // The drag is read from a smoothed velocity, not from each pointer step: a
  // high-rate mouse's one-pixel steps would swing the stretch axis every event.
  const velocity = useRef<DragVelocity>({ x: 0, y: 0 });
  const longSide = useRef(0);
  const springs = useMemo(() => ({
    press: new Spring(),
    strainX: new Spring(),
    strainY: new Spring(),
    bendX: new Spring(),
    bendY: new Spring(),
  }), []);

  const paint = useCallback((moving: boolean) => {
    const element = ref.current;
    if (!element) return;
    const amount = staticMotion ? 0 : 0.7;
    const pressure = clamp(springs.press.value, 0, 1.16);
    const lift = 1 + pressure * amount * 0.035;
    const strain = strainPose(springs.strainX.value, springs.strainY.value);
    const matrix = jellyMatrix(staticMotion ? 0 : strain.amount, strain.heading, lift);
    element.style.setProperty("--jelly-matrix", matrix.css);

    const anyNonResting =
      moving &&
      !staticMotion &&
      (pressure > 0.001 ||
        strain.amount > 0.001 ||
        Math.abs(springs.bendX.value) > 0.01 ||
        Math.abs(springs.bendY.value) > 0.01);

    // A held press stays lit (and refracting) after its spring settles.
    const held = !staticMotion && pressure > 0.001;
    if (anyNonResting || held || (moving && !staticMotion)) {
      const energy =
        strain.amount +
        Math.hypot(springs.bendX.value, springs.bendY.value) * 0.015;
      element.dataset.glassLive = "true";
      element.style.setProperty("--jelly-bend-x", `${springs.bendX.value}px`);
      element.style.setProperty("--jelly-bend-y", `${springs.bendY.value}px`);
      element.style.setProperty("--jelly-energy", energy.toFixed(4));
      element.style.setProperty("--jelly-press", pressure.toFixed(4));
      element.style.setProperty("--jelly-stretch", strain.amount.toFixed(4));
      element.style.setProperty("--jelly-heading", strain.heading.toFixed(4));
    } else {
      clearTransientJellyProperties(element);
      element.dataset.glassLive = "false";
    }
  }, [springs, staticMotion]);

  const start = useCallback(() => {
    if (staticMotion || frame.current !== null || typeof requestAnimationFrame === "undefined") return;
    previousTime.current = 0;
    const tick = (now: number) => {
      const dt = previousTime.current ? (now - previousTime.current) / 1000 : 1 / 60;
      previousTime.current = now;
      if (springs.press.target === 1) {
        // A held pointer that stops moving lets the drag go: the control
        // settles back to its pressed shape instead of keeping the last sway.
        if (now - previousPointer.current.time > 40) velocity.current = decayDragVelocity(velocity.current, dt);
        const strain = dragStrain(velocity.current, longSide.current);
        springs.strainX.target = strain.x;
        springs.strainY.target = strain.y;
        springs.bendX.target = clamp(velocity.current.x * 0.002, -11, 11) * 0.7;
        springs.bendY.target = clamp(velocity.current.y * 0.002, -11, 11) * 0.7;
      }
      springs.press.step(dt, MOTION.lens.press.stiffness, MOTION.lens.press.damping);
      springs.strainX.step(dt, MOTION.lens.stretch.stiffness, MOTION.lens.stretch.damping);
      springs.strainY.step(dt, MOTION.lens.stretch.stiffness, MOTION.lens.stretch.damping);
      springs.bendX.step(dt, MOTION.lens.bend.stiffness, MOTION.lens.bend.damping);
      springs.bendY.step(dt, MOTION.lens.bend.stiffness, MOTION.lens.bend.damping);
      springs.press.value = clamp(springs.press.value, 0, 1.16);
      const moving = Object.values(springs).some((spring) => spring.moving)
        || Math.hypot(velocity.current.x, velocity.current.y) > 4;
      paint(moving);
      if (moving) {
        frame.current = requestAnimationFrame(tick);
      } else {
        frame.current = null;
        previousTime.current = 0;
      }
    };
    frame.current = requestAnimationFrame(tick);
  }, [paint, springs, staticMotion]);

  const release = useCallback(() => {
    springs.press.target = 0;
    velocity.current = { x: 0, y: 0 };
    springs.strainX.target = 0;
    springs.strainY.target = 0;
    springs.bendX.target = 0;
    springs.bendY.target = 0;
    if (staticMotion) {
      for (const spring of Object.values(springs)) spring.snap(0);
      paint(false);
    } else {
      start();
    }
  }, [paint, springs, start, staticMotion]);

  const onPointerDown = useCallback((event: ReactPointerEvent<T>) => {
    if (event.button !== 0) return;
    springs.press.target = 1;
    previousPointer.current = { x: event.clientX, y: event.clientY, time: event.timeStamp };
    velocity.current = { x: 0, y: 0 };
    // Layout size, not the transformed rect: the press lift must not feed back.
    longSide.current = ref.current ? Math.max(ref.current.offsetWidth, ref.current.offsetHeight) : 0;
    if (ref.current) setPressOrigin(ref.current, event.clientX, event.clientY);
    if (!staticMotion) start();
    // Reduced motion: no lift, bounce or bending, the light simply appears.
    // It has its own variable: --jelly-press would drive the refraction too.
    else ref.current?.style.setProperty("--jelly-glow", "1");
  }, [springs, start, staticMotion]);

  const onPointerMove = useCallback((event: ReactPointerEvent<T>) => {
    if (staticMotion || springs.press.target !== 1) return;
    const previous = previousPointer.current;
    const dx = event.clientX - previous.x;
    const dy = event.clientY - previous.y;
    if (dx === 0 && dy === 0) return;
    velocity.current = smoothDragVelocity(velocity.current, dx, dy, event.timeStamp - previous.time);
    previousPointer.current = { x: event.clientX, y: event.clientY, time: event.timeStamp };
    if (ref.current) setPressOrigin(ref.current, event.clientX, event.clientY);
    start();
  }, [springs, start, staticMotion]);

  useEffect(() => {
    const element = ref.current;
    if (element && !element.dataset.glassLive) {
      element.dataset.glassLive = "false";
    }
  }, []);

  useEffect(() => {
    if (!staticMotion) return;
    if (frame.current !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame.current);
    frame.current = null;
    for (const spring of Object.values(springs)) spring.snap(0);
    paint(false);
  }, [paint, springs, staticMotion]);

  useEffect(() => () => {
    if (frame.current !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame.current);
  }, []);

  return {
    ref,
    handlers: {
      onPointerDown,
      onPointerMove,
      onPointerUp: release,
      onPointerCancel: release,
      onPointerLeave: release,
      onBlur: release,
      onKeyDown: (event: ReactKeyboardEvent<T>) => {
        if (event.key === "Enter" || event.key === " ") {
          springs.press.target = 1;
          if (ref.current) setPressOrigin(ref.current);
          if (!staticMotion) start();
          else ref.current?.style.setProperty("--jelly-glow", "1");
        }
      },
      onKeyUp: release,
    },
  };
}
