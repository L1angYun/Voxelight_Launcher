import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { IdleAnimation, SkinViewer as WebGLSkinViewer, type PlayerAnimation, type PlayerObject } from "skinview3d";
import type { BufferGeometry, Material, Object3D } from "three";
import { CapeTextureLoader, SkinTextureLoader, type SkinModel } from "../../components/skinTexture";
import { MOTION } from "../../design/motion";
import { cn } from "../../lib/utils";
import { CAPE_REST, GAIT, GAIT_STOP_MS, Gait, GaitAnimation, STANDING } from "./gait";
import { stepHeadAnglesInto, type HeadAngles, type HeadPointer } from "./headTracking";
import { applySkinLighting, type SkinLightingPreset } from "./lightingPresets";
import { SPIN, spinAtRest, stepSpinReturn, wrapAngle } from "./spin";
import "./character.css";

export type CharacterAnimation = "idle" | "walk" | "run" | "none";

const STILL_SAMPLE_SIZE = 32;
const STILL_CAPTURE_RETRIES = 3;
// A mode change cross-fades over 260 ms (MOTION.easeInOut) from the previous
// animation, which keeps playing underneath; leaving a walk or a sprint winds
// it down and eases into idle over GAIT_STOP_MS, and only then may rendering pause.
const POSE_BLEND_MS = 260;
// A stalled frame must not fast-forward a pose blend or a rest wind-down to its
// end in one step: each rendered frame advances the blend by at most one 60 Hz
// frame, so the limbs always move by at most one stride step and rendering
// pauses only after the wind-down has actually been drawn.
const MAX_POSE_STEP_SECONDS = 1 / 60;
// Idle lets the cape breathe, just visibly (radians either way).
const IDLE_CAPE_BREATH = .02;
// The resting three-quarter turn every view starts from and returns to.
const REST_YAW = -0.28;

interface JointPose { x: number; y: number; z: number }

interface CharacterPose {
  head: JointPose;
  body: JointPose;
  leftArm: JointPose;
  rightArm: JointPose;
  leftLeg: JointPose;
  rightLeg: JointPose;
  cape: JointPose;
  position: JointPose;
  rotation: JointPose;
}

function jointPose(node: { rotation: { x: number; y: number; z: number } }): JointPose {
  return { x: node.rotation.x, y: node.rotation.y, z: node.rotation.z };
}

/** Capture every joint the character animations write, so a mode change can blend from it. */
function capturePose(player: PlayerObject): CharacterPose {
  return {
    head: jointPose(player.skin.head),
    body: jointPose(player.skin.body),
    leftArm: jointPose(player.skin.leftArm),
    rightArm: jointPose(player.skin.rightArm),
    leftLeg: jointPose(player.skin.leftLeg),
    rightLeg: jointPose(player.skin.rightLeg),
    cape: jointPose(player.cape),
    position: { x: player.position.x, y: player.position.y, z: player.position.z },
    rotation: jointPose(player),
  };
}

/** skinview3d's animation setter resets the skeleton; re-arm the same neutral base per frame. */
function resetPose(player: PlayerObject) {
  player.resetJoints();
  player.position.set(0, 0, 0);
  player.rotation.set(0, 0, 0);
}

function blendNumber(from: number, to: number, weight: number): number {
  return from + (to - from) * weight;
}

function writeJoint(node: { rotation: { x: number; y: number; z: number } }, from: JointPose, to: JointPose, weight: number) {
  node.rotation.x = blendNumber(from.x, to.x, weight);
  node.rotation.y = blendNumber(from.y, to.y, weight);
  node.rotation.z = blendNumber(from.z, to.z, weight);
}

const shiftJoint = (start: JointPose, reference: JointPose, live: JointPose): JointPose => ({
  x: start.x + live.x - reference.x,
  y: start.y + live.y - reference.y,
  z: start.z + live.z - reference.z,
});

/** The pose on screen at a switch, carried on by the motion its animation still makes since then.
  The head holds: it follows the pointer, not the animation. */
function continuePose(start: CharacterPose, reference: CharacterPose, live: CharacterPose): CharacterPose {
  return {
    head: start.head,
    body: shiftJoint(start.body, reference.body, live.body),
    leftArm: shiftJoint(start.leftArm, reference.leftArm, live.leftArm),
    rightArm: shiftJoint(start.rightArm, reference.rightArm, live.rightArm),
    leftLeg: shiftJoint(start.leftLeg, reference.leftLeg, live.leftLeg),
    rightLeg: shiftJoint(start.rightLeg, reference.rightLeg, live.rightLeg),
    cape: shiftJoint(start.cape, reference.cape, live.cape),
    position: shiftJoint(start.position, reference.position, live.position),
    rotation: shiftJoint(start.rotation, reference.rotation, live.rotation),
  };
}

/** How far each animation's clock moved on its last frame: a switch continues from there. */
const lastProgressStep = new WeakMap<PlayerAnimation, number>();
/** Where the pose on screen was last frame on an animation's own clock. */
const shownProgress = (animation: PlayerAnimation) => animation.progress - (lastProgressStep.get(animation) ?? 0);
/** The walk or sprint still winding down under an idle that took over from it. */
const stoppingGait = new WeakMap<PlayerAnimation, GaitAnimation>();

/** An animation's own pose at a given point of its clock, without the head tracking added on top. */
function sampleAnimation(animation: PlayerAnimation, player: PlayerObject, progress: number): CharacterPose {
  const kept = animation.progress;
  animation.progress = progress;
  resetPose(player);
  (animation as unknown as { animate(player: PlayerObject, delta: number): void }).animate(player, 0);
  animation.progress = kept;
  return capturePose(player);
}

function applyPoseBlend(player: PlayerObject, from: CharacterPose, to: CharacterPose, weight: number) {
  writeJoint(player.skin.head, from.head, to.head, weight);
  writeJoint(player.skin.body, from.body, to.body, weight);
  writeJoint(player.skin.leftArm, from.leftArm, to.leftArm, weight);
  writeJoint(player.skin.rightArm, from.rightArm, to.rightArm, weight);
  writeJoint(player.skin.leftLeg, from.leftLeg, to.leftLeg, weight);
  writeJoint(player.skin.rightLeg, from.rightLeg, to.rightLeg, weight);
  writeJoint(player.cape, from.cape, to.cape, weight);
  player.position.set(
    blendNumber(from.position.x, to.position.x, weight),
    blendNumber(from.position.y, to.position.y, weight),
    blendNumber(from.position.z, to.position.z, weight),
  );
  player.rotation.set(
    blendNumber(from.rotation.x, to.rotation.x, weight),
    blendNumber(from.rotation.y, to.rotation.y, weight),
    blendNumber(from.rotation.z, to.rotation.z, weight),
  );
}

/** Evaluate a CSS cubic-bezier at x. The curve is monotone for MOTION.ease. */
function cubicBezierEase(progress: number, [x1, y1, x2, y2]: readonly [number, number, number, number]): number {
  const x = Math.min(1, Math.max(0, progress));
  if (x === 0 || x === 1) return x;
  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const sample = (t: number, a: number, b: number, c: number) => ((a * t + b) * t + c) * t;
  let low = 0;
  let high = 1;
  for (let step = 0; step < 12; step += 1) {
    const mid = (low + high) / 2;
    if (sample(mid, ax, bx, cx) < x) low = mid;
    else high = mid;
  }
  return sample((low + high) / 2, ay, by, cy);
}

/** True when a captured still has at least one painted pixel. A frame read
  before the character reached the drawing buffer is fully transparent. */
function stillShowsPixels(still: HTMLCanvasElement): boolean {
  const sample = document.createElement("canvas");
  sample.width = STILL_SAMPLE_SIZE;
  sample.height = STILL_SAMPLE_SIZE;
  const context = sample.getContext("2d", { willReadFrequently: true });
  if (!context) return false;
  try {
    context.drawImage(still, 0, 0, STILL_SAMPLE_SIZE, STILL_SAMPLE_SIZE);
    const { data } = context.getImageData(0, 0, STILL_SAMPLE_SIZE, STILL_SAMPLE_SIZE);
    for (let index = 3; index < data.length; index += 4) if (data[index] > 0) return true;
  } catch {
    // An unreadable sample cannot prove the still shows the character.
  }
  return false;
}

/**
 * B402-25: returning to Home in Lite used to rebuild the WebGL viewer and
 * recapture before the character appeared. Keep the last still for the same
 * appearance in module scope, so the next mount has a painted character in its
 * first effect instead of a blank stage.
 */
interface CachedStill {
  key: string;
  width: number;
  height: number;
  canvas: HTMLCanvasElement;
}
const stillCache = new Map<string, CachedStill>();
const STILL_CACHE_LIMIT = 4;

function stillKeyFor(
  skinUrl: string | null | undefined,
  capeUrl: string | null | undefined,
  model: SkinModel,
  mode: CharacterAnimation,
  lighting: SkinLightingPreset,
): string {
  return JSON.stringify([skinUrl, capeUrl, model, mode, lighting]);
}

function cloneStill(canvas: HTMLCanvasElement): HTMLCanvasElement {
  const clone = document.createElement("canvas");
  clone.width = canvas.width;
  clone.height = canvas.height;
  clone.getContext("2d")?.drawImage(canvas, 0, 0);
  return clone;
}

function rememberStill(key: string, canvas: HTMLCanvasElement, width: number, height: number): void {
  if (width < 1 || height < 1) return;
  stillCache.delete(key);
  stillCache.set(key, { key, width, height, canvas: cloneStill(canvas) });
  while (stillCache.size > STILL_CACHE_LIMIT) {
    const oldest = stillCache.keys().next().value;
    if (oldest === undefined) break;
    stillCache.delete(oldest);
  }
}

interface WarmViewerEntry {
  viewer: WebGLSkinViewer;
  canvas: HTMLCanvasElement;
  loader: SkinTextureLoader;
  capeLoader: CapeTextureLoader;
  skinUrl: string | null;
  capeUrl: string | null;
  model: SkinModel;
  lost: boolean;
  onParkedContextLost: (event: Event) => void;
}

let warmViewerEntry: WarmViewerEntry | null = null;

function disposeViewerResources(
  instance: WebGLSkinViewer,
  loader: SkinTextureLoader | null,
  capeLoader: CapeTextureLoader | null,
  canvas: HTMLCanvasElement,
): void {
  loader?.dispose();
  capeLoader?.dispose();
  const geometries = new Set<BufferGeometry>();
  const materials = new Set<Material>();
  instance.scene.traverse((object: Object3D) => {
    const mesh = object as typeof object & { geometry?: BufferGeometry; material?: Material | Material[] };
    if (mesh.geometry) geometries.add(mesh.geometry);
    if (mesh.material) {
      for (const material of Array.isArray(mesh.material) ? mesh.material : [mesh.material]) {
        materials.add(material);
      }
    }
  });
  instance.dispose();
  for (const geometry of geometries) geometry.dispose();
  for (const material of materials) material.dispose();
  instance.composer.dispose();
  instance.fxaaPass.material.dispose();
  instance.renderer.forceContextLoss();
  canvas.remove();
}

/** Dispose any parked warm WebGL viewer immediately (e.g. when entering Lite/reduced-motion or tests). */
export function disposeWarmCharacterViewer(): void {
  const entry = warmViewerEntry;
  if (!entry) return;
  warmViewerEntry = null;
  entry.canvas.removeEventListener("webglcontextlost", entry.onParkedContextLost);
  if (!entry.viewer.disposed) {
    disposeViewerResources(entry.viewer, entry.loader, entry.capeLoader, entry.canvas);
  } else {
    entry.loader.dispose();
    entry.capeLoader.dispose();
    entry.canvas.remove();
  }
}

function takeWarmViewer(): WarmViewerEntry | null {
  const entry = warmViewerEntry;
  if (!entry) return null;
  warmViewerEntry = null;
  entry.canvas.removeEventListener("webglcontextlost", entry.onParkedContextLost);
  if (entry.lost || entry.viewer.disposed) {
    disposeViewerResources(entry.viewer, entry.loader, entry.capeLoader, entry.canvas);
    return null;
  }
  return entry;
}

function parkWarmViewer(params: Omit<WarmViewerEntry, "lost" | "onParkedContextLost">): void {
  disposeWarmCharacterViewer();
  const entry: WarmViewerEntry = {
    ...params,
    lost: false,
    onParkedContextLost: (event: Event) => {
      event.preventDefault();
      entry.lost = true;
      if (warmViewerEntry === entry) {
        disposeWarmCharacterViewer();
      }
    },
  };
  entry.canvas.addEventListener("webglcontextlost", entry.onParkedContextLost);
  warmViewerEntry = entry;
}

/** Test seam: forget the warm Lite stills between character tests. */
export function resetCharacterStillCache(): void {
  stillCache.clear();
}

function useReducedMotion() {
  const [reduced, setReduced] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false,
  );
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReduced(media.matches);
    update();
    media.addEventListener?.("change", update);
    media.addListener?.(update);
    return () => {
      media.removeEventListener?.("change", update);
      media.removeListener?.(update);
    };
  }, []);
  return reduced;
}

export function CharacterCanvas({
  skinUrl,
  capeUrl,
  model = "auto",
  paused = false,
  interactive = false,
  autoRotate = interactive,
  animation = "idle",
  headPointer = null,
  label,
  className,
  onError,
  retryLabel,
  errorLabel,
  resetToken = 0,
  deferMs = 0,
  freeze = false,
  keepWarm = false,
  lighting = "celadon",
  spin = false,
}: {
  skinUrl?: string | null;
  capeUrl?: string | null;
  model?: SkinModel;
  paused?: boolean;
  interactive?: boolean;
  autoRotate?: boolean;
  animation?: CharacterAnimation;
  /** Normalized pointer within the canvas: x,y in [-1,1] relative to center.
    Null returns the head to the native animation. Running keeps looking forward. */
  headPointer?: { x: number; y: number } | null;
  label: string;
  className?: string;
  onError?: (message: string) => void;
  retryLabel?: string;
  errorLabel?: string;
  resetToken?: number;
  /** Delay only viewer construction; existing viewers still apply resources immediately. */
  deferMs?: number;
  /** Keep the last fully loaded frame as a plain 2D image and release the WebGL viewer.
    Used where the scene is static anyway (Lite / reduced motion), so no GPU context stays resident. */
  freeze?: boolean;
  /** Park the live WebGL viewer in a single-slot warm pool across page switches instead of
    tearing down the context and recompiling shaders on every mount. */
  keepWarm?: boolean;
  /** Traditional stage lighting rig for Skin Workshop views. */
  lighting?: SkinLightingPreset;
  /** Drag sideways to turn the character and see all of it (Home hero). On
    release it eases back to the resting angle. Ignored with `interactive`,
    which has its own orbit controls, and on a frozen still. */
  spin?: boolean;
}) {
  const mountRef = useRef<HTMLDivElement>(null);
  const { t } = useTranslation();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const viewerRef = useRef<WebGLSkinViewer | null>(null);
  const loaderRef = useRef<SkinTextureLoader | null>(null);
  const capeLoaderRef = useRef<CapeTextureLoader | null>(null);
  const pendingStartRef = useRef<(() => void) | null>(null);
  const deferRef = useRef(deferMs);
  deferRef.current = deferMs;
  const cameraTouched = useRef(false);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const headPointerRef = useRef<HeadPointer | null>(null);
  const headAnglesRef = useRef<HeadAngles>({ x: 0, y: 0 });
  const windowBlurredRef = useRef(false);
  if (headPointerRef.current !== headPointer) {
    headPointerRef.current = headPointer;
    // A fresh pointer update (or explicit leave) after window blur resumes
    // smooth tracking from the current head pose without snapping.
    windowBlurredRef.current = false;
  }
  const reducedMotion = useReducedMotion();
  const mode = reducedMotion ? "none" : animation;
  const stillKey = stillKeyFor(skinUrl, capeUrl, model, mode, lighting);
  const cachedStill = freeze ? stillCache.get(stillKey) : undefined;
  const [viewer, setViewer] = useState<WebGLSkinViewer | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [capeError, setCapeError] = useState<string | null>(null);
  const [visible, setVisible] = useState(!document.hidden);
  const [frozen, setFrozen] = useState(Boolean(cachedStill));
  // Non-zero only while the current viewer shows a successfully applied skin.
  // `loading` cannot gate the still: a rebuilt viewer inherits a stale false
  // from the frozen path, and a skin load can resolve without applying. Each
  // applied skin gets a new number rather than `true`: when a model change
  // hides the player and the new skin applies before React renders again,
  // "not ready" and "ready" land in one batch, and a boolean would look
  // unchanged, so the still would never be taken.
  const [skinReady, setSkinReady] = useState(0);
  const skinApplied = useRef(0);
  const [capeSettled, setCapeSettled] = useState(true);
  const labelRef = useRef(label);
  labelRef.current = label;
  const keepWarmRef = useRef(keepWarm);
  keepWarmRef.current = keepWarm;
  const freezeRef = useRef(freeze);
  freezeRef.current = freeze;
  const frozenRef = useRef(frozen);
  frozenRef.current = frozen;
  const contextLostRef = useRef(false);
  const loadedSkinRef = useRef<{ skinUrl: string | null; model: SkinModel }>({ skinUrl: null, model: "auto" });
  const loadedCapeRef = useRef<string | null>(null);
  const warmLoadedRef = useRef<{ skinUrl: string | null; model: SkinModel; capeUrl: string | null | undefined } | null>(null);
  const stillRef = useRef<HTMLCanvasElement | null>(null);
  if (stillRef.current === null && cachedStill) {
    const clone = cloneStill(cachedStill.canvas);
    clone.setAttribute("role", "img");
    clone.tabIndex = -1;
    clone.dataset.characterStill = "true";
    clone.dataset.stillKey = stillKey;
    clone.dataset.cssWidth = String(cachedStill.width);
    clone.dataset.cssHeight = String(cachedStill.height);
    stillRef.current = clone;
  }
  const inView = useRef(true);
  const shouldAutoRotate = autoRotate && interactive && !reducedMotion;
  const playbackPaused = paused || !visible || (mode === "none" && !shouldAutoRotate);
  // The mode effect reads the live playback state without re-creating an
  // animation when only a pause/visibility toggle changes.
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const playbackPausedRef = useRef(playbackPaused);
  playbackPausedRef.current = playbackPaused;
  const appliedModeRef = useRef<CharacterAnimation | null>(null);
  const appliedViewerRef = useRef<WebGLSkinViewer | null>(null);
  // True only while the app asked to pause but the wind-down to idle is still
  // playing its final frames; rendering pauses when it lands.
  const restBlendActiveRef = useRef(false);
  const spinRef = useRef(spin && !interactive);
  spinRef.current = spin && !interactive;
  // True from the press until the turn is back at rest; the head stops
  // following the pointer meanwhile, since the pointer is turning the body.
  const spinActiveRef = useRef(false);
  const endSpinRef = useRef<(() => void) | null>(null);
  const resetSpinRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    canvasRef.current?.setAttribute("aria-label", label);
  }, [label]);

  useEffect(() => {
    const update = () => setVisible(!document.hidden && inView.current);
    const onBlur = () => { windowBlurredRef.current = true; };
    document.addEventListener("visibilitychange", update);
    window.addEventListener("blur", onBlur);
    return () => {
      document.removeEventListener("visibilitychange", update);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  useEffect(() => {
    let stopped = false;
    let timer: number | undefined;
    let teardown: (() => void) | undefined;
    function setup() {
      const mount = mountRef.current;
      if (!mount) return;
      const still = stillRef.current;
      if (frozen && still) {
        // A cached still from another window size would stretch; rebuild instead
        // of showing a wrong aspect ratio for one frame.
        const cachedWidth = Number(still.dataset.cssWidth);
        const cachedHeight = Number(still.dataset.cssHeight);
        if ((cachedWidth > 0 && Math.abs(mount.clientWidth - cachedWidth) > 2)
          || (cachedHeight > 0 && Math.abs(mount.clientHeight - cachedHeight) > 2)) {
          stillRef.current = null;
          setFrozen(false);
          return;
        }
        // The still replaces the viewer in place; a real layout change rebuilds
        // and recaptures so the image is never stretched to a new aspect.
        still.setAttribute("aria-label", label);
        mount.append(still);
        const captured = { width: mount.clientWidth, height: mount.clientHeight };
        const stale = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => {
          if (Math.abs(mount.clientWidth - captured.width) > 2 || Math.abs(mount.clientHeight - captured.height) > 2) setFrozen(false);
        });
        stale?.observe(mount);
        setLoading(false);
        return () => { stale?.disconnect(); still.remove(); };
      }
      let active = true;
      let instance: WebGLSkinViewer;
      let observer: ResizeObserver | undefined;
      let intersectionObserver: IntersectionObserver | undefined;
      let canvas: HTMLCanvasElement;
      contextLostRef.current = false;
      const reportFailure = (message: string) => {
        if (!active) return;
        setError(message);
        setLoading(false);
        onErrorRef.current?.(message);
      };
      if (freezeRef.current || frozenRef.current) {
        disposeWarmCharacterViewer();
      }
      const warm = keepWarmRef.current && !freezeRef.current && !frozenRef.current && attempt === 0
        ? takeWarmViewer()
        : null;
      if (warm) {
        instance = warm.viewer;
        canvas = warm.canvas;
        canvasRef.current = canvas;
        canvas.setAttribute("role", "img");
        canvas.setAttribute("aria-label", labelRef.current);
        canvas.tabIndex = interactive ? 0 : -1;
        mount.append(canvas);
        instance.controls.enablePan = false;
        instance.controls.enableDamping = false;
        instance.controls.enableRotate = interactive;
        instance.controls.enableZoom = interactive;
        instance.controls.minDistance = 30;
        instance.controls.maxDistance = 140;
        instance.autoRotateSpeed = 0.32;
        cameraTouched.current = false;
        instance.playerWrapper.rotation.set(0, REST_YAW, 0);
        instance.resetCameraPose();
        instance.controls.update();
        viewerRef.current = instance;
        loaderRef.current = warm.loader;
        capeLoaderRef.current = warm.capeLoader;
        loadedSkinRef.current = { skinUrl: warm.skinUrl, model: warm.model };
        loadedCapeRef.current = warm.capeUrl;
        warmLoadedRef.current = { skinUrl: warm.skinUrl, model: warm.model, capeUrl: warm.capeUrl };
        setError(null);
        setViewer(instance);
      } else {
        canvas = document.createElement("canvas");
        canvasRef.current = canvas;
        canvas.setAttribute("role", "img");
        canvas.setAttribute("aria-label", labelRef.current);
        canvas.tabIndex = interactive ? 0 : -1;
        mount.append(canvas);
        try {
          instance = new WebGLSkinViewer({
            canvas,
            width: Math.max(1, mount.clientWidth),
            height: Math.max(1, mount.clientHeight),
            pixelRatio: Math.min(window.devicePixelRatio || 1, 2),
            zoom: 0.76,
            renderPaused: true,
          });
          instance.controls.enablePan = false;
          instance.controls.enableDamping = false;
          instance.controls.enableRotate = interactive;
          instance.controls.enableZoom = interactive;
          instance.controls.minDistance = 30;
          instance.controls.maxDistance = 140;
          instance.autoRotateSpeed = 0.32;
          instance.playerWrapper.rotation.y = REST_YAW;
          viewerRef.current = instance;
          loaderRef.current = new SkinTextureLoader(instance);
          capeLoaderRef.current = new CapeTextureLoader(instance);
          loadedSkinRef.current = { skinUrl: null, model: "auto" };
          loadedCapeRef.current = null;
          warmLoadedRef.current = null;
          setError(null);
          setViewer(instance);
        } catch {
          canvas.remove();
          reportFailure("renderer.unavailable");
          return () => {
            active = false;
          };
        }
      }

      const render = () => {
        if (active && !instance.disposed) instance.render();
      };
      const resize = () => {
        if (!active || instance.disposed) return;
        const { width, height } = mount.getBoundingClientRect();
        if (width < 1 || height < 1) return;
        instance.setSize(Math.round(width), Math.round(height));
        if (!cameraTouched.current) instance.zoom = Math.max(0.3, Math.min(0.76, width / height));
        render();
      };
      const touchCamera = () => {
        cameraTouched.current = true;
      };
      const release = () => canvas.dispatchEvent(new MouseEvent("mouseup"));
      const contextLost = (event: Event) => {
        event.preventDefault();
        contextLostRef.current = true;
        reportFailure("renderer.unavailable");
      };
      const keydown = (event: globalThis.KeyboardEvent) => {
        if (!interactive || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "+", "=", "-"].includes(event.key)) return;
        event.preventDefault();
        cameraTouched.current = true;
        if (event.key === "ArrowLeft" || event.key === "ArrowRight")
          instance.playerWrapper.rotation.y += event.key === "ArrowLeft" ? -0.12 : 0.12;
        else if (event.key === "ArrowUp" || event.key === "ArrowDown")
          instance.playerWrapper.rotation.x = Math.max(
            -0.6,
            Math.min(0.6, instance.playerWrapper.rotation.x + (event.key === "ArrowUp" ? -0.08 : 0.08)),
          );
        else {
          const distance = instance.camera.position.length();
          const next = Math.max(30, Math.min(140, distance * (event.key === "-" ? 1.1 : 0.9)));
          instance.camera.position.multiplyScalar(next / distance);
          instance.controls.update();
        }
        render();
      };
      // Drag-to-turn: the yaw follows the pointer while held, then a critically
      // damped spring carries the release speed back to the resting angle.
      let spinPointer: number | null = null;
      let spinOffset = 0;
      let spinVelocity = 0;
      let spinLastX = 0;
      let spinLastTime = 0;
      let spinFrame: number | undefined;
      const applySpin = () => {
        if (instance.disposed) return;
        instance.playerWrapper.rotation.y = REST_YAW + spinOffset;
        // A paused viewer draws only on request; a playing one picks it up next frame.
        if (instance.renderPaused) render();
      };
      const stopSpinFrame = () => {
        if (spinFrame !== undefined) cancelAnimationFrame(spinFrame);
        spinFrame = undefined;
      };
      const settleSpin = (now: number) => {
        spinFrame = undefined;
        if (!active || instance.disposed) return;
        const next = stepSpinReturn(spinOffset, spinVelocity, Math.min(.1, Math.max(0, now - spinLastTime) / 1000));
        spinLastTime = now;
        spinOffset = next.offset;
        spinVelocity = next.velocity;
        if (spinAtRest(spinOffset, spinVelocity)) {
          spinOffset = 0;
          spinVelocity = 0;
          spinActiveRef.current = false;
          canvas.dataset.spin = "idle";
        } else spinFrame = requestAnimationFrame(settleSpin);
        applySpin();
      };
      const releaseSpin = (fling: boolean) => {
        if (spinPointer === null) return;
        const pointer = spinPointer;
        spinPointer = null;
        try { if (canvas.hasPointerCapture?.(pointer)) canvas.releasePointerCapture(pointer); } catch { /* already released */ }
        const now = performance.now();
        if (!fling || now - spinLastTime > SPIN.flingWindowMs) spinVelocity = 0;
        spinVelocity = Math.max(-SPIN.maxVelocity, Math.min(SPIN.maxVelocity, spinVelocity));
        // The same pose at the nearest equivalent angle: the way home is the short one.
        spinOffset = wrapAngle(spinOffset);
        spinLastTime = now;
        canvas.dataset.spin = "returning";
        stopSpinFrame();
        spinFrame = requestAnimationFrame(settleSpin);
      };
      const spinDown = (event: PointerEvent) => {
        if (!spinRef.current || event.button !== 0 || !event.isPrimary || spinPointer !== null) return;
        event.preventDefault();
        // A press during the return picks the turn up where it is.
        stopSpinFrame();
        spinPointer = event.pointerId;
        spinLastX = event.clientX;
        spinLastTime = performance.now();
        spinVelocity = 0;
        spinActiveRef.current = true;
        canvas.dataset.spin = "dragging";
        try { canvas.setPointerCapture?.(event.pointerId); } catch { /* the pointer is already gone */ }
      };
      const spinMove = (event: PointerEvent) => {
        if (event.pointerId !== spinPointer) return;
        const now = performance.now();
        const step = (event.clientX - spinLastX) * SPIN.radPerPx;
        const dt = Math.max(8, now - spinLastTime) / 1000;
        spinLastX = event.clientX;
        spinLastTime = now;
        spinOffset += step;
        // The fling is the recent speed, not one noisy sample.
        spinVelocity = spinVelocity * .6 + (step / dt) * .4;
        applySpin();
      };
      const spinUp = (event: PointerEvent) => {
        if (event.pointerId === spinPointer) releaseSpin(event.type === "pointerup");
      };
      const spinBlur = () => releaseSpin(false);
      endSpinRef.current = () => releaseSpin(false);
      resetSpinRef.current = () => {
        spinPointer = null;
        stopSpinFrame();
        spinOffset = 0;
        spinVelocity = 0;
        spinActiveRef.current = false;
        canvas.dataset.spin = "idle";
      };
      canvas.dataset.spin = "idle";
      canvas.addEventListener("pointerdown", spinDown);
      canvas.addEventListener("pointermove", spinMove);
      canvas.addEventListener("pointerup", spinUp);
      canvas.addEventListener("pointercancel", spinUp);
      canvas.addEventListener("lostpointercapture", spinUp);
      window.addEventListener("blur", spinBlur);
      instance.controls.addEventListener("change", render);
      instance.controls.addEventListener("start", touchCamera);
      canvas.addEventListener("keydown", keydown);
      canvas.addEventListener("webglcontextlost", contextLost);
      window.addEventListener("pointerup", release);
      window.addEventListener("pointercancel", release);
      window.addEventListener("blur", release);
      window.addEventListener("resize", resize);
      if (typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver(resize);
        observer.observe(mount);
      }
      inView.current = true;
      if (typeof IntersectionObserver !== "undefined") {
        intersectionObserver = new IntersectionObserver(([entry]) => {
          if (!active) return;
          inView.current = entry.isIntersecting;
          setVisible(!document.hidden && inView.current);
        }, { threshold: 0.01 });
        intersectionObserver.observe(mount);
      }
      resize();

      return () => {
        active = false;
        observer?.disconnect();
        intersectionObserver?.disconnect();
        window.removeEventListener("resize", resize);
        window.removeEventListener("pointerup", release);
        window.removeEventListener("pointercancel", release);
        window.removeEventListener("blur", release);
        window.removeEventListener("blur", spinBlur);
        canvas.removeEventListener("pointerdown", spinDown);
        canvas.removeEventListener("pointermove", spinMove);
        canvas.removeEventListener("pointerup", spinUp);
        canvas.removeEventListener("pointercancel", spinUp);
        canvas.removeEventListener("lostpointercapture", spinUp);
        stopSpinFrame();
        if (spinPointer !== null) {
          try { canvas.releasePointerCapture(spinPointer); } catch { /* already released */ }
        }
        spinActiveRef.current = false;
        delete canvas.dataset.spin;
        if (endSpinRef.current) endSpinRef.current = null;
        if (resetSpinRef.current) resetSpinRef.current = null;
        // A parked viewer goes back into the pool at rest.
        if (!instance.disposed) instance.playerWrapper.rotation.y = REST_YAW;
        canvas.removeEventListener("keydown", keydown);
        canvas.removeEventListener("webglcontextlost", contextLost);
        instance.controls.removeEventListener("change", render);
        instance.controls.removeEventListener("start", touchCamera);
        const loader = loaderRef.current;
        const capeLoader = capeLoaderRef.current;
        loaderRef.current = null;
        capeLoaderRef.current = null;
        viewerRef.current = null;
        canvasRef.current = null;
        warmLoadedRef.current = null;
        setViewer((current) => (current === instance ? null : current));
        if (
          keepWarmRef.current &&
          !freezeRef.current &&
          !frozenRef.current &&
          !contextLostRef.current &&
          !instance.disposed &&
          loader &&
          capeLoader
        ) {
          loader.cancel?.();
          capeLoader.cancel?.();
          instance.renderPaused = true;
          instance.autoRotate = false;
          instance.animation = null;
          canvas.remove();
          parkWarmViewer({
            viewer: instance,
            canvas,
            loader,
            capeLoader,
            skinUrl: loadedSkinRef.current.skinUrl,
            capeUrl: loadedCapeRef.current,
            model: loadedSkinRef.current.model,
          });
          return;
        }
        disposeViewerResources(instance, loader, capeLoader, canvas);
      };
    }
    const create = () => {
      timer = undefined;
      if (stopped) return;
      // An attempted construction is no longer pending, even if it throws.
      pendingStartRef.current = null;
      teardown = setup();
    };
    const schedule = () => {
      if (stopped || viewerRef.current) return;
      if (frozen && stillRef.current) { create(); return; }
      if (timer !== undefined) window.clearTimeout(timer);
      setLoading(true);
      setError(null);
      setCapeError(null);
      if (deferRef.current > 0) timer = window.setTimeout(create, deferRef.current);
      else create();
    };
    pendingStartRef.current = schedule;
    schedule();
    return () => {
      stopped = true;
      if (timer !== undefined) window.clearTimeout(timer);
      if (pendingStartRef.current === schedule) pendingStartRef.current = null;
      teardown?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt, interactive, frozen]);

  useEffect(() => {
    // Resource changes reschedule a pending construction only. Once present,
    // the viewer keeps its controls, camera and current animation.
    if (!viewerRef.current) pendingStartRef.current?.();
  }, [skinUrl, capeUrl, deferMs]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    if (
      warmLoadedRef.current &&
      skinUrl &&
      warmLoadedRef.current.skinUrl === skinUrl &&
      warmLoadedRef.current.model === model
    ) {
      warmLoadedRef.current.skinUrl = null;
      viewer.playerWrapper.visible = true;
      viewer.render();
      skinApplied.current += 1;
      setSkinReady(skinApplied.current);
      setLoading(false);
      setError(null);
      return;
    }
    let active = true;
    setLoading(true);
    setError(null);
    setSkinReady(0);
    viewer.playerWrapper.visible = false;
    viewer.render();
    if (!skinUrl) {
      loadedSkinRef.current = { skinUrl: null, model };
      setLoading(false);
      return;
    }
    void loaderRef.current?.load(skinUrl, model).then((applied) => {
      if (!active || viewer.disposed) return;
      if (applied) {
        loadedSkinRef.current = { skinUrl, model };
        viewer.playerWrapper.visible = true;
        viewer.render();
        skinApplied.current += 1;
        setSkinReady(skinApplied.current);
      }
      setLoading(false);
    }).catch((cause: unknown) => {
      if (!active) return;
      const message = cause instanceof Error ? cause.message : "skin.loadFailed";
      setError(message);
      setLoading(false);
      onErrorRef.current?.(message);
    });
    return () => {
      active = false;
    };
  }, [viewer, skinUrl, model]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    if (warmLoadedRef.current && warmLoadedRef.current.capeUrl === (capeUrl ?? null)) {
      warmLoadedRef.current.capeUrl = undefined;
      setCapeError(null);
      setCapeSettled(true);
      return;
    }
    let active = true;
    setCapeError(null);
    setCapeSettled(false);
    void capeLoaderRef.current?.load(null, "cape").then(() => {
      if (!active || viewer.disposed || !capeUrl) {
        if (active && !capeUrl) loadedCapeRef.current = null;
        return null;
      }
      return capeLoaderRef.current?.load(capeUrl, "cape");
    }).then((applied) => {
      if (active && applied && !viewer.disposed) {
        loadedCapeRef.current = capeUrl ?? null;
        viewer.render();
      }
      if (active) setCapeSettled(true);
    }).catch((cause: unknown) => {
      if (!active) return;
      setCapeSettled(true);
      const message = cause instanceof Error ? cause.message : "cape.loadFailed";
      setCapeError(message);
      onErrorRef.current?.(message);
    });
    return () => {
      active = false;
    };
  }, [viewer, capeUrl]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    // A rebuilt viewer starts a fresh skeleton: there is no pose to blend from.
    const sameViewer = appliedViewerRef.current === viewer;
    const previous = sameViewer ? appliedModeRef.current : null;
    const previousAnimation = sameViewer ? viewer.animation : null;
    appliedViewerRef.current = viewer;
    appliedModeRef.current = mode;
    restBlendActiveRef.current = false;

    // Assigning animation resets the pose and clock; the wrapper below restores
    // the captured pose on the first frame and cross-fades to the new output.
    // A walk or sprint picks up the stride on screen, also one still winding down.
    const previousGait = previousAnimation instanceof GaitAnimation
      ? previousAnimation
      : previousAnimation ? stoppingGait.get(previousAnimation) : undefined;
    const handOver = previousGait?.handOver(shownProgress(previousGait));
    const next = mode === "walk" || mode === "run"
      ? new GaitAnimation(new Gait(GAIT[mode], handOver?.seed ?? STANDING, handOver?.age ?? 0))
      : mode === "idle" ? new IdleAnimation() : null;
    if (mode === "run" || mode === "none") {
      headAnglesRef.current.x = 0;
      headAnglesRef.current.y = 0;
    }
    if (next) {
      const animation = next;
      let frameDelta = 0;
      const baseUpdate = animation.update.bind(animation);
      animation.addAnimation((player, progress) => {
        const head = player.skin.head;
        if (mode === "idle") player.cape.rotation.x = CAPE_REST + Math.sin(progress * 2) * IDLE_CAPE_BREATH;
        if (mode === "run") {
          headAnglesRef.current.x = 0;
          headAnglesRef.current.y = 0;
          head.rotation.x = 0;
          head.rotation.y = 0;
          return;
        }
        const pointer = windowBlurredRef.current || spinActiveRef.current ? null : headPointerRef.current;
        const angles = stepHeadAnglesInto(headAnglesRef.current, pointer, 0, 0, frameDelta);
        head.rotation.x = angles.x;
        head.rotation.y = angles.y;
      });

      const previousActive = previous !== null && previous !== "none" && previous !== mode;
      const leavingGait = previous === "walk" || previous === "run";
      const resting = mode === "idle" && leavingGait;
      // At rest the app requests paused=true in the same commit as the idle
      // switch, so the blend is allowed to finish before rendering pauses.
      const wantsRestPause = resting && pausedRef.current && visibleRef.current;
      const poseBlend = previousActive && visibleRef.current && (!playbackPausedRef.current || wantsRestPause);
      const fromPose = poseBlend ? capturePose(viewer.playerObject) : null;
      // Nothing freezes at a switch: the pose on screen keeps moving under the
      // cross-fade. A new walk or sprint carries it on with its own motion, so
      // the first step comes at the gait's own pace; going to idle, the walk or
      // sprint being left keeps playing and winds down like a player stopping.
      const carry = next instanceof GaitAnimation;
      const restWindDown = leavingGait && !carry;
      const source = fromPose && !carry ? previousAnimation : null;
      if (source instanceof GaitAnimation) {
        source.retarget(0);
        stoppingGait.set(animation, source);
      }
      const sourceStart = source ? sampleAnimation(source, viewer.playerObject, shownProgress(source)) : null;
      let targetStart: CharacterPose | null = null;
      const blendMs = leavingGait && !carry ? GAIT_STOP_MS : POSE_BLEND_MS;
      let blendElapsed = 0;
      let blendDone = false;
      if (wantsRestPause) {
        restBlendActiveRef.current = true;
        // The app asked to pause in this commit, but the rest blend still needs
        // frames; the completion below pauses again once it has landed.
        viewer.renderPaused = false;
      }

      animation.update = (player, deltaTime) => {
        const rawDelta = Number.isFinite(deltaTime) ? Math.max(0, deltaTime) : 0;
        const delta = restWindDown && fromPose && !blendDone
          ? Math.min(rawDelta, MAX_POSE_STEP_SECONDS)
          : rawDelta;
        frameDelta = delta;
        lastProgressStep.set(animation, delta * animation.speed);
        // The switch frame shows exactly what was on screen; later frames move
        // it on by the motion its source makes from there.
        let sourceNow: CharacterPose | null = null;
        if (fromPose && !blendDone && source && (blendElapsed > 0 || delta > 0)) {
          sourceNow = sampleAnimation(source, player, source.progress);
          lastProgressStep.set(source, delta * source.speed);
          source.progress += delta * source.speed;
        }
        // skinview3d animations only write the joints they own. Sampling from
        // a neutral base keeps untouched joints (e.g. idle legs) out of the
        // target pose instead of letting the previous blend leak in.
        resetPose(player);
        baseUpdate(player, delta);
        // Once the cross-fade lands, the target pose is already the output;
        // only keep sampling while the blend is still moving.
        if (!fromPose || blendDone) return;
        const toPose = capturePose(player);
        targetStart ??= toPose;
        const fromNow = carry
          ? continuePose(fromPose, targetStart, toPose)
          : sourceNow && sourceStart ? continuePose(fromPose, sourceStart, sourceNow) : fromPose;
        blendElapsed = Math.min(blendMs, blendElapsed + delta * 1000);
        applyPoseBlend(player, fromNow, toPose, cubicBezierEase(blendElapsed / blendMs, MOTION.easeInOut));
        if (!blendDone && blendElapsed >= blendMs) {
          blendDone = true;
          stoppingGait.delete(animation);
          if (wantsRestPause) {
            restBlendActiveRef.current = false;
            // draw() re-arms its animation frame after update() returns, so
            // pause on the microtask: the last blended frame still reaches
            // the screen and the next requested frame is cancelled.
            queueMicrotask(() => {
              if (!viewer.disposed && playbackPausedRef.current && visibleRef.current) viewer.renderPaused = true;
            });
          }
        }
      };
    }
    viewer.animation = next;
    // Show the selected mode immediately, including a static native frame in
    // lite mode. A zero delta keeps the pose at the blend origin (or at the
    // new animation's first frame when there is nothing to blend from).
    next?.update(viewer.playerObject, 0);
    viewer.render();
  }, [viewer, mode]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    viewer.autoRotate = shouldAutoRotate;
    // A rest blend owns the loop until its last frame; visibility still pauses it.
    viewer.renderPaused = playbackPaused && !(restBlendActiveRef.current && visible);
    if (!viewer.renderPaused) viewer.render();
  }, [viewer, shouldAutoRotate, playbackPaused, visible]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    applySkinLighting(viewer, lighting);
  }, [viewer, lighting]);

  useEffect(() => {
    if (!resetToken || !viewer || viewer.disposed) return;
    cameraTouched.current = false;
    resetSpinRef.current?.();
    viewer.playerWrapper.rotation.set(0, REST_YAW, 0);
    const mount = mountRef.current;
    viewer.zoom = Math.max(0.3, Math.min(0.76, (mount?.clientWidth || 300) / (mount?.clientHeight || 400)));
    viewer.resetCameraPose();
    viewer.controls.update();
    viewer.render();
  }, [resetToken, viewer]);

  useEffect(() => {
    // Turning the spin off mid-drag (a launch starts, say) lets go and eases home.
    if (!spin || interactive) endSpinRef.current?.();
  }, [spin, interactive]);

  useEffect(() => {
    if (freeze) disposeWarmCharacterViewer();
    // Any change to what the still shows, or leaving the frozen context,
    // rebuilds the live viewer (which recaptures if freeze still applies).
    if (!freeze || (stillRef.current && stillRef.current.dataset.stillKey !== stillKey)) {
      stillRef.current = null;
      if (frozen) setFrozen(false);
    }
  }, [freeze, frozen, stillKey]);

  useEffect(() => {
    // `playerWrapper.visible` is read directly as well: in the commit that
    // builds a new viewer, the skin effect has already hidden the player while
    // this render still carries the previous `skinReady`.
    if (!freeze || frozen || !viewer || viewer.disposed || !skinReady || !viewer.playerWrapper.visible
      || !capeSettled || error || capeError) return;
    let frame: number | undefined;
    let retries = 0;
    const capture = () => {
      frame = undefined;
      if (viewer.disposed || !viewer.playerWrapper.visible) return;
      const source = canvasRef.current;
      if (!source || source.width < 1 || source.height < 1) return;
      // Render and copy in the same task: the drawing buffer is not preserved
      // after compositing, so a later read could be blank.
      viewer.render();
      const still = document.createElement("canvas");
      still.width = source.width;
      still.height = source.height;
      const context = still.getContext("2d");
      if (!context) return;
      context.drawImage(source, 0, 0);
      if (!stillShowsPixels(still)) {
        // A blank still would leave only the floor shadow on screen. Keep the
        // paused live viewer (never release WebGL for a failed capture) and
        // try again on the next few frames.
        if (retries < STILL_CAPTURE_RETRIES) {
          retries += 1;
          frame = requestAnimationFrame(capture);
        }
        return;
      }
      still.setAttribute("role", "img");
      still.tabIndex = -1;
      still.dataset.characterStill = "true";
      still.dataset.stillKey = stillKey;
      still.dataset.cssWidth = String(mountRef.current?.clientWidth ?? 0);
      still.dataset.cssHeight = String(mountRef.current?.clientHeight ?? 0);
      stillRef.current = still;
      rememberStill(stillKey, still, mountRef.current?.clientWidth ?? 0, mountRef.current?.clientHeight ?? 0);
      setFrozen(true);
    };
    capture();
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [freeze, frozen, viewer, skinReady, capeSettled, error, capeError, stillKey]);

  return (
    <div
      className={cn("vx-character-canvas", className)}
      data-character-state={error || capeError ? "error" : loading ? "loading" : "ready"}
      data-skin-url={skinUrl ?? ""}
      data-skin-model={model}
      data-cape-url={capeUrl ?? ""}
      data-visible={visible}
      data-character-animation={mode}
      data-character-paused={playbackPaused}
      data-character-frozen={frozen}
      data-character-spin={spin && !interactive && !frozen ? "true" : "false"}
    >
      <div className="vx-character-canvas__mount" ref={mountRef} aria-busy={loading} />
      {error || capeError ? (
        <div className="vx-character-canvas__error" role="alert">
          <span>{errorLabel ?? (error === "renderer.unavailable" ? t("shell:errors.renderer.unavailable") : error ? t("shell:errors.skin.loadFailed") : capeError ? t("shell:errors.cape.loadFailed") : t("shell:errors.renderer.unavailable"))}</span>
          <button type="button" data-character-retry onClick={() => setAttempt((value) => value + 1)}>
            {retryLabel ?? t("common:actions.retry")}
          </button>
        </div>
      ) : null}
    </div>
  );
}
