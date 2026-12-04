import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FunctionAnimation, IdleAnimation, WalkingAnimation, SkinViewer as WebGLSkinViewer } from "skinview3d";
import type { BufferGeometry, Material, Object3D } from "three";
import { CapeTextureLoader, SkinTextureLoader, type SkinModel } from "../../components/skinTexture";
import { cn } from "../../lib/utils";
import { stepHeadAnglesInto, type HeadAngles, type HeadPointer } from "./headTracking";
import { applySkinLighting, type SkinLightingPreset } from "./lightingPresets";
import "./character.css";

export type CharacterAnimation = "idle" | "walk" | "run" | "none";

const STILL_SAMPLE_SIZE = 32;
const STILL_CAPTURE_RETRIES = 3;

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

function groundedRun() {
  return new FunctionAnimation((player, progress) => {
    // Original grounded, empty-handed gait: phase .6662 per tick, arm/leg
    // amplitudes 1 and 1.4. A steady full stride advances at 20 ticks/second.
    const ticks = progress * 20;
    const swing = Math.cos(ticks * .6662 + Math.PI / 2);
    const armBob = Math.sin(ticks * .067) * .05;
    const armSpread = Math.cos(ticks * .09) * .05 + .05;
    player.skin.leftLeg.rotation.x = -swing * 1.4;
    player.skin.rightLeg.rotation.x = swing * 1.4;
    player.skin.leftArm.rotation.x = swing - armBob;
    player.skin.rightArm.rotation.x = -swing + armBob;
    // skinview3d's up axis reverses the original model's outward z rotation.
    player.skin.leftArm.rotation.z = armSpread;
    player.skin.rightArm.rotation.z = -armSpread;
    // There is no world velocity to drive cape physics in a stationary preview.
    player.cape.rotation.x = Math.PI * .06 + Math.sin(progress * 2) * .01;
  });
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
  lighting = "celadon",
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
  /** Traditional stage lighting rig for Skin Workshop views. */
  lighting?: SkinLightingPreset;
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
  const [viewer, setViewer] = useState<WebGLSkinViewer | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [capeError, setCapeError] = useState<string | null>(null);
  const [visible, setVisible] = useState(!document.hidden);
  const [frozen, setFrozen] = useState(false);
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
  const stillRef = useRef<HTMLCanvasElement | null>(null);
  const inView = useRef(true);
  const reducedMotion = useReducedMotion();
  const mode = reducedMotion ? "none" : animation;
  const shouldAutoRotate = autoRotate && interactive && !reducedMotion;
  const playbackPaused = paused || !visible || (mode === "none" && !shouldAutoRotate);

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
      const canvas = document.createElement("canvas");
      canvasRef.current = canvas;
      canvas.setAttribute("role", "img");
      canvas.setAttribute("aria-label", label);
      canvas.tabIndex = interactive ? 0 : -1;
      mount.append(canvas);
      const reportFailure = (message: string) => {
        if (!active) return;
        setError(message);
        setLoading(false);
        onErrorRef.current?.(message);
      };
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
        instance.playerWrapper.rotation.y = -0.28;
        viewerRef.current = instance;
        loaderRef.current = new SkinTextureLoader(instance);
        capeLoaderRef.current = new CapeTextureLoader(instance);
        setError(null);
        setViewer(instance);
      } catch {
        canvas.remove();
        reportFailure("renderer.unavailable");
        return () => {
          active = false;
        };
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
        canvas.removeEventListener("keydown", keydown);
        canvas.removeEventListener("webglcontextlost", contextLost);
        instance.controls.removeEventListener("change", render);
        instance.controls.removeEventListener("start", touchCamera);
        loaderRef.current?.dispose();
        loaderRef.current = null;
        capeLoaderRef.current?.dispose();
        capeLoaderRef.current = null;
        viewerRef.current = null;
        const geometries = new Set<BufferGeometry>();
        const materials = new Set<Material>();
        instance.scene.traverse((object: Object3D) => {
          const mesh = object as typeof object & { geometry?: BufferGeometry; material?: Material | Material[] };
          if (mesh.geometry) geometries.add(mesh.geometry);
          if (mesh.material)
            for (const material of Array.isArray(mesh.material) ? mesh.material : [mesh.material]) materials.add(material);
        });
        instance.dispose();
        for (const geometry of geometries) geometry.dispose();
        for (const material of materials) material.dispose();
        instance.composer.dispose();
        instance.fxaaPass.material.dispose();
        instance.renderer.forceContextLoss();
        canvas.remove();
        canvasRef.current = null;
        setViewer((current) => (current === instance ? null : current));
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
  }, [attempt, interactive, label, frozen]);

  useEffect(() => {
    // Resource changes reschedule a pending construction only. Once present,
    // the viewer keeps its controls, camera and current animation.
    if (!viewerRef.current) pendingStartRef.current?.();
  }, [skinUrl, capeUrl, deferMs]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    let active = true;
    setLoading(true);
    setError(null);
    setSkinReady(0);
    viewer.playerWrapper.visible = false;
    viewer.render();
    if (!skinUrl) {
      setLoading(false);
      return;
    }
    void loaderRef.current?.load(skinUrl, model).then((applied) => {
      if (!active || viewer.disposed) return;
      if (applied) {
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
    let active = true;
    setCapeError(null);
    setCapeSettled(false);
    void capeLoaderRef.current?.load(null, "cape").then(() => {
      if (!active || viewer.disposed || !capeUrl) return null;
      return capeLoaderRef.current?.load(capeUrl, "cape");
    }).then((applied) => {
      if (active && applied && !viewer.disposed) viewer.render();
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
    // Assigning animation resets the pose and clock; pause separately to retain the stride.
    const next = mode === "walk" ? new WalkingAnimation() : mode === "run" ? groundedRun() : mode === "idle" ? new IdleAnimation() : null;
    if (mode === "run" || mode === "none") {
      headAnglesRef.current.x = 0;
      headAnglesRef.current.y = 0;
    }
    if (next) {
      let frameDelta = 0;
      const baseUpdate = next.update.bind(next);
      next.update = (player, deltaTime) => {
        frameDelta = deltaTime;
        baseUpdate(player, deltaTime);
      };
      next.addAnimation((player) => {
        const head = player.skin.head;
        if (mode === "run") {
          headAnglesRef.current.x = 0;
          headAnglesRef.current.y = 0;
          head.rotation.x = 0;
          head.rotation.y = 0;
          return;
        }
        const restX = mode === "walk" ? head.rotation.x : 0;
        const restY = mode === "walk" ? head.rotation.y : 0;
        const pointer = windowBlurredRef.current ? null : headPointerRef.current;
        const angles = stepHeadAnglesInto(headAnglesRef.current, pointer, restX, restY, frameDelta);
        head.rotation.x = angles.x;
        head.rotation.y = angles.y;
      });
    }
    viewer.animation = next;
    // Show the selected mode immediately, including a static native frame in
    // lite mode. A zero delta neither starts a clock nor advances the stride.
    next?.update(viewer.playerObject, 0);
    viewer.render();
  }, [viewer, mode]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    viewer.autoRotate = shouldAutoRotate;
    viewer.renderPaused = playbackPaused;
    if (!viewer.renderPaused) viewer.render();
  }, [viewer, shouldAutoRotate, playbackPaused]);

  useEffect(() => {
    if (!viewer || viewer.disposed) return;
    applySkinLighting(viewer, lighting);
  }, [viewer, lighting]);

  useEffect(() => {
    if (!resetToken || !viewer || viewer.disposed) return;
    cameraTouched.current = false;
    viewer.playerWrapper.rotation.set(0, -0.28, 0);
    const mount = mountRef.current;
    viewer.zoom = Math.max(0.3, Math.min(0.76, (mount?.clientWidth || 300) / (mount?.clientHeight || 400)));
    viewer.resetCameraPose();
    viewer.controls.update();
    viewer.render();
  }, [resetToken, viewer]);

  useEffect(() => {
    // Any change to what the still shows, or leaving the frozen context,
    // rebuilds the live viewer (which recaptures if freeze still applies).
    const key = JSON.stringify([skinUrl, capeUrl, model, mode, lighting]);
    if (!freeze || (stillRef.current && stillRef.current.dataset.stillKey !== key)) {
      stillRef.current = null;
      if (frozen) setFrozen(false);
    }
  }, [freeze, frozen, skinUrl, capeUrl, model, mode, lighting]);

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
      still.dataset.stillKey = JSON.stringify([skinUrl, capeUrl, model, mode, lighting]);
      stillRef.current = still;
      setFrozen(true);
    };
    capture();
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [freeze, frozen, viewer, skinReady, capeSettled, error, capeError, skinUrl, capeUrl, model, mode, lighting]);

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
