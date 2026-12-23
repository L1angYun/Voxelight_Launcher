// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import { ISLAND_TOP_Y, dollyEye, groundHit, makeCamera, projectPoint, type Camera, type Vec3 } from "./camera";
import type { Tier } from "./qualityTier";
import { LaunchStage, STAGE_CAMP, STAGE_FIRE, STAGE_FLOATS, STAGE_FRAGMENT, STAGE_GATE, STAGE_VERTEX, stageInstances, type LaunchCue } from "./launchStage";
import { Weather, WEATHER_FRAGMENT, WEATHER_VERTEX } from "./weather";
import type { WorldWeather, WorldMaterial, RGB, WorldPalette } from "./types";
export type { RGB, WorldPalette } from "./types";
import { createWorldPaletteBlender } from "./paletteBlend";
import type { WorldFrame } from "./worldDirector";
import { terrainFlipBand } from "./terrainFlip";
import type { PsoPrewarmResult, PsoPrewarmSlice } from "./psoPrewarm";
import { GLYPH_TEX_SIDE, GLYPH_TEX_SLOTS, buildGlyphTargetBuffer } from "./glyphConstellation";
import { BLUR_FRAGMENT, COMPOSITE_FRAGMENT, FULLSCREEN_VERTEX, SKY_FRAGMENT, TERRAIN_FRAGMENT,
  THRESHOLD_FRAGMENT, VOXEL_FRAGMENT, VOXEL_VERTEX, SIMULATION_FRAGMENT, POINT_VERTEX, POINT_FRAGMENT } from "./shaders";
export interface WorldDrawMetrics {
  cpuMs: number; gpuMs: number | null;
  /** A complete scene was submitted; a busy GPU leaves this false. */
  submitted: boolean;
  /** The points pass and final composite were submitted without a rendering failure. */
  pointsSubmitted: boolean;
}
/** A CSS-pixel rectangle in the world host, measured from its top-left. */
export interface QuietBand {
  x: number; y: number; width: number; height: number;
}
export interface WorldRenderer {
  readonly capabilities: { webgl2: true; floatTargets: boolean; hardware: boolean };
  readonly material: WorldMaterial;
  readonly melt: number;
  readonly frontMax: number;
  resize(cssWidth: number, cssHeight: number, dpr: number): void;
  setTier(tier: Tier): void;
  /** `immediate` snaps to a sample the colour store has already eased. */
  setPalette(palette: WorldPalette, immediate?: boolean): void;
  setAnchor(ndc: [number, number]): void;
  /** The world point the island is built around, in NDC. Home's seat, not the feet. */
  setIslandSeat(ndc: [number, number] | null): void;
  /** The island's projected top centre in CSS pixels of the host canvas. */
  readonly islandTop: { x: number; y: number } | null;
  setPointer(ndc: [number, number] | null): void;
  press(ndc: [number, number]): void;
  release(): void;
  shock(ndc: [number, number]): void;
  /** The page header's calm zone, in CSS px of the host; dots there stay <=35%. */
  setQuietBand(rect: QuietBand | null): void;
  /** `stage` is the launch cue from Home. "off" clears the island at once, for a paused still. */
  /** `wind` is the wind outside, from none (0) to a gale (1). */
  draw(frame: WorldFrame, dtSeconds: number, weather?: WorldWeather, stage?: LaunchCue | "off" | null, wind?: number): WorldDrawMetrics;
  /** Nonblocking completion check; never submits another frame. */
  pollFrameComplete(): boolean;
  /**
   * One bounded, idempotent shader-prewarm slice (P28 / FX-11): links at most
   * one lazy program (the particle pair, then the launch stage) on the existing
   * context. It submits no draw and allocates no target, and it returns `done`
   * without any GL call once every program is linked.
   */
  prewarmSlice(slice: PsoPrewarmSlice): PsoPrewarmResult;
  dispose(releaseContext?: boolean): void;
}
type Callbacks = { onLost(): void; onRestored(): void };
interface TimerExtension { TIME_ELAPSED_EXT: number; GPU_DISJOINT_EXT: number }
interface Target { texture: WebGLTexture; framebuffer: WebGLFramebuffer; width: number; height: number }
interface Program { program: WebGLProgram; uniforms: Map<string, WebGLUniformLocation | null> }

/** A scope owns all allocations made before a framebuffer or program can fail. */
class ResourceScope {
  private releases: (() => void)[] = [];
  own<T>(value: T | null, release: (value: T) => void): T {
    if (value === null) throw new Error("WebGL resource allocation failed");
    this.releases.push(() => release(value));
    return value;
  }
  dispose() {
    for (const release of this.releases.reverse()) release();
    this.releases = [];
  }
}
interface FieldResources { scope: ResourceScope; targets: [Target, Target]; read: number; grid: number }
interface ParticleTarget { position: WebGLTexture; velocity: WebGLTexture; framebuffer: WebGLFramebuffer }
interface ParticlePrograms { scope: ResourceScope; simulation: Program; points: Program }
interface ParticleProgramDraft { scope: ResourceScope; simulation: Program }
interface ParticleResources {
  scope: ResourceScope; programs: ParticlePrograms; targets: [ParticleTarget, ParticleTarget];
  side: number; read: number; initialized: boolean;
  glyph: WebGLTexture | null; glyphUploadId: number; glyphBuffer: Float32Array | null;
}
interface SurfaceResources {
  scope: ResourceScope; scene: Target;
  drawFramebuffer: WebGLFramebuffer; multisampled: boolean; width: number; height: number;
}
interface BloomResources {
  scope: ResourceScope; targets: [Target, Target]; width: number; height: number;
}
interface CoreResources {
  scope: ResourceScope; empty: WebGLVertexArrayObject; cubes: WebGLVertexArrayObject;
  weather?: Program | null;
  stage?: { program: Program; blocks: WebGLVertexArrayObject; count: number } | null;
  terrain: Program; voxel: Program; sky: Program; threshold: Program; blur: Program; composite: Program;
}
const SPAN = 160;
const LATTICE_EPSILON = .01;
const MAX_SURFACE_PIXELS = 2560 * 1440;
const OFFSET: [number, number] = [0, -46];
const SUN_LENGTH = Math.hypot(.72, .4, .16);
const SUN: RGB = [.72 / SUN_LENGTH, .4 / SUN_LENGTH, .16 / SUN_LENGTH];
const SUN_XZ_LENGTH = Math.hypot(SUN[0], SUN[2]);
const DEFAULT_WARM: RGB = [154 / 255, 113 / 255, 83 / 255];
const DEFAULT_COLD: RGB = [96 / 255, 110 / 255, 155 / 255];
const DEFAULT_PALETTE: WorldPalette = {
  ink: [7 / 255, 8 / 255, 11 / 255], point: [236 / 255, 231 / 255, 218 / 255],
  accent: [0, 120 / 255, 212 / 255], haze: [.25, .27, .32],
  ambient: [.25, .27, .32], warm: DEFAULT_WARM, cold: DEFAULT_COLD, light: false,
};
const DEFAULT_TIER: Tier = { kind: "animated", particleSide: 256, grid: 160, dprCap: 2, forceSolid: false };

/**
 * The CSS lattice tokens are read once per renderer: the point pitch is the
 * 22 px macro field and the dot is its 2 px cell. At device scale the pitch is
 * rounded to an integer device-pixel step so DPR 1.25/1.5/2 never leaves a
 * partial dot cell (DL-10 / LAT-02).
 */
function cssPx(name: string, fallback: number): number {
  if (typeof document === "undefined" || typeof getComputedStyle !== "function") return fallback;
  try {
    const value = Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  } catch {
    return fallback;
  }
}

function computeVisibleRadius(origin: readonly [number, number]): number {
  const half = SPAN / 2;
  const xs = [OFFSET[0] - half, OFFSET[0] + half];
  const zs = [OFFSET[1] - half, OFFSET[1] + half];
  let maxDist = 0;
  for (const x of xs) {
    for (const z of zs) maxDist = Math.max(maxDist, Math.hypot(x - origin[0], z - origin[1]));
  }
  return maxDist + 2;
}

function cubeVertices(): Float32Array {
  const faces: [Vec3, Vec3[]][] = [
    [[0, 1, 0], [[-.5, .5, -.5], [-.5, .5, .5], [.5, .5, .5], [.5, .5, -.5]]],
    [[0, 0, 1], [[-.5, -.5, .5], [.5, -.5, .5], [.5, .5, .5], [-.5, .5, .5]]],
    [[0, 0, -1], [[.5, -.5, -.5], [-.5, -.5, -.5], [-.5, .5, -.5], [.5, .5, -.5]]],
    [[1, 0, 0], [[.5, -.5, .5], [.5, -.5, -.5], [.5, .5, -.5], [.5, .5, .5]]],
    [[-1, 0, 0], [[-.5, -.5, -.5], [-.5, -.5, .5], [-.5, .5, .5], [-.5, .5, -.5]]],
    // Only a turning top cell exposes its underside. Keep this face last.
    [[0, -1, 0], [[-.5, -.5, -.5], [.5, -.5, -.5], [.5, -.5, .5], [-.5, -.5, .5]]],
  ];
  const data: number[] = [];
  for (const [normal, points] of faces) for (const index of [0, 1, 2, 0, 2, 3]) data.push(...points[index], ...normal);
  return new Float32Array(data);
}

/**
 * Where the lit ring is drawn. A wide growing edge puts the visible crystal
 * surface inside the outer radius; a ring at the frontier stays on that rising
 * surface so it hands over instead of disappearing past the front, also while
 * it fades out after a cancel. The thaw ring already rides its full surface.
 */
export function visibleRingRadius(frame: Pick<WorldFrame, "ring" | "thaw">, edge: number, band: number): number {
  const ridesThaw = frame.thaw > 0 && Math.abs(frame.ring - frame.thaw) < 1e-3;
  return ridesThaw ? frame.ring : Math.max(0, frame.ring - Math.max(0, edge - band) * .5);
}

/**
 * A launch crystallizes the ground around Home's island. A reading page looks down on
 * the field from close above, where the same crystals become a wall behind the page,
 * so they sink back into the lattice while a reading page shows and regrow on Home.
 */
export function visibleCrystal(frame: Pick<WorldFrame, "cry" | "thaw" | "home">): { cry: number; thaw: number } {
  const reach = Number.isFinite(frame.home) ? Math.min(1, Math.max(0, frame.home)) : 1;
  return { cry: frame.cry * reach, thaw: frame.thaw * reach };
}

export function createWorldRenderer(canvas: HTMLCanvasElement, callbacks: Callbacks): WorldRenderer | null {
  let context: WebGL2RenderingContext | null;
  try { context = canvas.getContext("webgl2", { alpha: true, premultipliedAlpha: true, antialias: false, preserveDrawingBuffer: false, powerPreference: "high-performance" }); }
  catch { return null; }
  if (!context) return null;
  const gl = context;
  let hardware = true;
  try {
    const debug = gl.getExtension("WEBGL_debug_renderer_info");
    if (debug) {
      const name = String(gl.getParameter(debug.UNMASKED_RENDERER_WEBGL));
      hardware = !/swiftshader|llvmpipe|software|basic render/i.test(name);
    }
  } catch {
    // A driver without debug renderer info is treated as hardware: the context
    // itself was created, and the glass probe already did its own hardware test.
  }
  const capabilities: { webgl2: true; floatTargets: boolean; hardware: boolean } = { webgl2: true, floatTargets: false, hardware };
  const paletteBlender = createWorldPaletteBlender(DEFAULT_PALETTE, DEFAULT_WARM, DEFAULT_COLD);
  const dotPitchCss = cssPx("--lattice-pitch", 22);
  const dotSizeCss = cssPx("--lattice-dot-size", 2);
  let palette = DEFAULT_PALETTE, tier = { ...DEFAULT_TIER };
  let quietBand: QuietBand | null = null;
  let hasDrawnPalette = false;
  let core: CoreResources | null = null, field: FieldResources | null = null, surface: SurfaceResources | null = null;
  let bloom: BloomResources | null = null;
  let particles: ParticleResources | null = null, particlePrograms: ParticlePrograms | null = null;
  let particleDraft: ParticleProgramDraft | null = null;
  let actualMaterial: WorldMaterial = "solid";
  let lastSubmittedMaterial: WorldMaterial = "solid";
  let cssWidth = 2, cssHeight = 2, requestedDpr = 1;
  let anchor: [number, number] = [.62, -.66], pointer: [number, number] | null = null;
  let islandSeat: [number, number] | null = null;
  let islandTop: { x: number; y: number } | null = null;
  let islandOrigin: [number, number] | null = null;
  let lastFrontMax = computeVisibleRadius([16, 6]);
  let pointerStrength = 0, pointerMovedAt = -Infinity, terrainTime = 0;
  let pointerTarget: [number, number] | null = null;
  let growthEdge = 0;
  let lastHit: [number, number] | null = null, holding = false, holdTime = 0, meltAmount = 0;
  let meltAt: [number, number] = [99999, 99999], shockAt: [number, number] = [99999, 99999];
  let pendingShock: [number, number] | null = null, shockTime = -9;
  let lost = false, terminal = false, disposed = false, lossCount = 0;
  let timer: TimerExtension | null = null;
  let pendingQueries: WebGLQuery[] = [];
  let frameFence: WebGLSync | null = null;
  let pendingSimulationDt = 0;
  let paletteDirty = false;

  function ownTexture(scope: ResourceScope) { return scope.own(gl.createTexture(), value => gl.deleteTexture(value)); }
  function ownFramebuffer(scope: ResourceScope) { return scope.own(gl.createFramebuffer(), value => gl.deleteFramebuffer(value)); }
  function ownRenderbuffer(scope: ResourceScope) { return scope.own(gl.createRenderbuffer(), value => gl.deleteRenderbuffer(value)); }
  function assertFramebuffer() {
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) throw new Error("Incomplete world framebuffer");
  }
  function textureStorage(texture: WebGLTexture, width: number, height: number, float: boolean, filter: number) {
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, float ? gl.RGBA32F : gl.RGBA8, width, height, 0, gl.RGBA, float ? gl.FLOAT : gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }
  function target(scope: ResourceScope, width: number, height: number, filter: number = gl.LINEAR): Target {
    const texture = ownTexture(scope), framebuffer = ownFramebuffer(scope);
    textureStorage(texture, width, height, false, filter);
    gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
    assertFramebuffer();
    return { texture, framebuffer, width, height };
  }
  function probeFloatTargets(): boolean {
    if (!gl.getExtension("EXT_color_buffer_float")) return false;
    const scope = new ResourceScope();
    try {
      const framebuffer = ownFramebuffer(scope);
      gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
      for (let attachment = 0; attachment < 2; attachment++) {
        const texture = ownTexture(scope);
        textureStorage(texture, 2, 2, true, gl.NEAREST);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + attachment, gl.TEXTURE_2D, texture, 0);
      }
      gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1]);
      return gl.checkFramebufferStatus(gl.FRAMEBUFFER) === gl.FRAMEBUFFER_COMPLETE && gl.getError() === gl.NO_ERROR;
    } catch { return false; }
    finally { scope.dispose(); gl.bindFramebuffer(gl.FRAMEBUFFER, null); }
  }
  function compile(type: number, source: string): WebGLShader {
    const shader = gl.createShader(type);
    if (!shader) throw new Error("World shader allocation failed");
    try {
      gl.shaderSource(shader, source); gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader) ?? "World shader compilation failed");
      return shader;
    } catch (error) { gl.deleteShader(shader); throw error; }
  }
  function program(scope: ResourceScope, vertex: string, fragment: string): Program {
    const program = scope.own(gl.createProgram(), value => gl.deleteProgram(value));
    let vs: WebGLShader | null = null, fs: WebGLShader | null = null;
    try {
      vs = compile(gl.VERTEX_SHADER, vertex); gl.attachShader(program, vs);
      fs = compile(gl.FRAGMENT_SHADER, fragment); gl.attachShader(program, fs); gl.linkProgram(program);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) ?? "World program link failed");
      return { program, uniforms: new Map() };
    } finally {
      if (vs) { gl.detachShader(program, vs); gl.deleteShader(vs); }
      if (fs) { gl.detachShader(program, fs); gl.deleteShader(fs); }
    }
  }
  /** The shared cube mesh in its own vertex array, left bound for further attributes. */
  function createCubes(scope: ResourceScope): WebGLVertexArrayObject {
    const cubes = scope.own(gl.createVertexArray(), value => gl.deleteVertexArray(value));
    const vertices = scope.own(gl.createBuffer(), value => gl.deleteBuffer(value));
    gl.bindVertexArray(cubes); gl.bindBuffer(gl.ARRAY_BUFFER, vertices); gl.bufferData(gl.ARRAY_BUFFER, cubeVertices(), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 24, 0);
    gl.enableVertexAttribArray(1); gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 24, 12);
    return cubes;
  }
  /** Linked by the idle prewarm or by the first launch. A driver refusing it only costs the gate. */
  function ensureStage(c: CoreResources) {
    if (c.stage !== undefined) return c.stage;
    try {
      const linked = program(c.scope, STAGE_VERTEX, STAGE_FRAGMENT), blocks = createCubes(c.scope);
      const data = stageInstances(), instances = c.scope.own(gl.createBuffer(), value => gl.deleteBuffer(value));
      gl.bindBuffer(gl.ARRAY_BUFFER, instances); gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      for (let index = 0; index < 3; index++) {
        gl.enableVertexAttribArray(2 + index);
        gl.vertexAttribPointer(2 + index, 4, gl.FLOAT, false, STAGE_FLOATS * 4, index * 16);
        gl.vertexAttribDivisor(2 + index, 1);
      }
      c.stage = { program: linked, blocks, count: data.length / STAGE_FLOATS };
    } catch { c.stage = null; }
    gl.bindVertexArray(null); gl.bindBuffer(gl.ARRAY_BUFFER, null);
    return c.stage;
  }
  function createCore(): CoreResources {
    const scope = new ResourceScope();
    try {
      const terrain = program(scope, FULLSCREEN_VERTEX, TERRAIN_FRAGMENT), voxel = program(scope, VOXEL_VERTEX, VOXEL_FRAGMENT);
      const sky = program(scope, FULLSCREEN_VERTEX, SKY_FRAGMENT), threshold = program(scope, FULLSCREEN_VERTEX, THRESHOLD_FRAGMENT);
      const blur = program(scope, FULLSCREEN_VERTEX, BLUR_FRAGMENT), composite = program(scope, FULLSCREEN_VERTEX, COMPOSITE_FRAGMENT);
      const empty = scope.own(gl.createVertexArray(), value => gl.deleteVertexArray(value));
      const cubes = createCubes(scope);
      gl.bindVertexArray(null); gl.bindBuffer(gl.ARRAY_BUFFER, null);
      return { scope, empty, cubes, terrain, voxel, sky, threshold, blur, composite };
    } catch (error) { scope.dispose(); throw error; }
  }
  function createField(grid: number): FieldResources {
    const scope = new ResourceScope();
    try {
      const targets: [Target, Target] = [target(scope, grid, grid, gl.NEAREST), target(scope, grid, grid, gl.NEAREST)];
      gl.clearColor(0, 0, 0, 0);
      for (const item of targets) { gl.bindFramebuffer(gl.FRAMEBUFFER, item.framebuffer); gl.clear(gl.COLOR_BUFFER_BIT); }
      return { scope, targets, read: 0, grid };
    } catch (error) { scope.dispose(); throw error; }
  }
  // The particle pair is linked lazily (or by the idle prewarm, one program
  // per slice) and then cached for the renderer's lifetime; only context loss
  // and dispose release it.
  function linkParticleSimulation() {
    if (particlePrograms || particleDraft) return;
    const scope = new ResourceScope();
    try { particleDraft = { scope, simulation: program(scope, FULLSCREEN_VERTEX, SIMULATION_FRAGMENT) }; }
    catch (error) { scope.dispose(); throw error; }
  }
  function ensureParticlePrograms(): ParticlePrograms | null {
    if (particlePrograms) return particlePrograms;
    try {
      linkParticleSimulation();
      const { scope, simulation } = particleDraft!;
      particlePrograms = { scope, simulation, points: program(scope, POINT_VERTEX, POINT_FRAGMENT) };
      particleDraft = null;
      return particlePrograms;
    } catch { releaseParticlePrograms(); return null; }
  }
  function createParticles(side: number): ParticleResources {
    // Programs deliberately outlive the simulation targets. Page switches keep
    // the lattice and never relinked, but a Settings material toggle (solid and
    // back) and a tier change that releases the targets (frame-budget
    // downgrade, reduced motion or contrast toggled off again) used to relink
    // both programs on the next lattice frame.
    const programs = ensureParticlePrograms();
    if (!programs) throw new Error("World particle program allocation failed");
    const scope = new ResourceScope();
    try {
      const pair = (): ParticleTarget => {
        const framebuffer = ownFramebuffer(scope), position = ownTexture(scope), velocity = ownTexture(scope);
        gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
        for (const [index, texture] of [position, velocity].entries()) {
          textureStorage(texture, side, side, true, gl.NEAREST);
          gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + index, gl.TEXTURE_2D, texture, 0);
        }
        gl.drawBuffers([gl.COLOR_ATTACHMENT0, gl.COLOR_ATTACHMENT1]); assertFramebuffer();
        return { position, velocity, framebuffer };
      };
      const targets: [ParticleTarget, ParticleTarget] = [pair(), pair()];
      if (gl.getError() !== gl.NO_ERROR) throw new Error("World float texture allocation failed");
      return { scope, programs, targets, side, read: 0, initialized: false, glyph: null, glyphUploadId: 0, glyphBuffer: null };
    } catch (error) { scope.dispose(); throw error; }
    finally { gl.bindFramebuffer(gl.FRAMEBUFFER, null); }
  }
  function clearPointerInteraction(clearPointer = true) {
    holding = false; holdTime = 0; meltAmount = 0;
    if (clearPointer) { pointerStrength = 0; pointerTarget = null; }
    lastHit = null;
    meltAt = [99999, 99999];
  }
  function clearInteraction(clearPointer = true) {
    clearPointerInteraction(clearPointer);
    pendingShock = null; shockTime = -9;
    shockAt = [99999, 99999];
  }
  function releaseParticles() {
    particles?.scope.dispose(); particles = null; actualMaterial = "solid";
  }
  function releaseParticlePrograms() {
    particlePrograms?.scope.dispose(); particlePrograms = null;
    particleDraft?.scope.dispose(); particleDraft = null;
  }
  function particleMaterialAllowed() {
    return tier.kind === "animated" && !tier.forceSolid && tier.particleSide > 0 && capabilities.floatTargets;
  }
  function samples(): number {
    try {
      const color = Array.from(gl.getInternalformatParameter(gl.RENDERBUFFER, gl.RGBA8, gl.SAMPLES) as Int32Array);
      const depth = Array.from(gl.getInternalformatParameter(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, gl.SAMPLES) as Int32Array);
      return Math.max(0, ...color.filter(value => value <= 4 && depth.includes(value)));
    } catch { return 0; }
  }
  function createSurface(width: number, height: number, sampleCount: number): SurfaceResources {
    const scope = new ResourceScope();
    try {
      const scene = target(scope, width, height);
      const drawFramebuffer = sampleCount ? ownFramebuffer(scope) : scene.framebuffer;
      gl.bindFramebuffer(gl.FRAMEBUFFER, drawFramebuffer);
      if (sampleCount) {
        const color = ownRenderbuffer(scope); gl.bindRenderbuffer(gl.RENDERBUFFER, color);
        gl.renderbufferStorageMultisample(gl.RENDERBUFFER, sampleCount, gl.RGBA8, width, height);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, color);
      }
      const depth = ownRenderbuffer(scope); gl.bindRenderbuffer(gl.RENDERBUFFER, depth);
      if (sampleCount) gl.renderbufferStorageMultisample(gl.RENDERBUFFER, sampleCount, gl.DEPTH_COMPONENT24, width, height);
      else gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, width, height);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depth);
      assertFramebuffer();
      return { scope, scene, drawFramebuffer, multisampled: sampleCount > 0, width, height };
    } catch (error) { scope.dispose(); throw error; }
  }
  function releaseBloom() {
    bloom?.scope.dispose();
    bloom = null;
  }
  function ensureBloom(sceneWidth: number, sceneHeight: number): BloomResources {
    const bw = Math.max(1, sceneWidth >> 2), bh = Math.max(1, sceneHeight >> 2);
    if (bloom && bloom.width === bw && bloom.height === bh) return bloom;
    const scope = new ResourceScope();
    try {
      const targets: [Target, Target] = [target(scope, bw, bh), target(scope, bw, bh)];
      releaseBloom();
      bloom = { scope, targets, width: bw, height: bh };
      return bloom;
    } catch (error) { scope.dispose(); throw error; }
  }
  function dimensions(): [number, number] {
    const maximum = Math.max(2, Math.min(Number(gl.getParameter(gl.MAX_TEXTURE_SIZE)), Number(gl.getParameter(gl.MAX_RENDERBUFFER_SIZE))));
    const dpr = Math.min(requestedDpr, tier.dprCap);
    let scale = Math.min(dpr, maximum / cssWidth, maximum / cssHeight);
    const area = (cssWidth * scale) * (cssHeight * scale);
    if (area > MAX_SURFACE_PIXELS) scale *= Math.sqrt(MAX_SURFACE_PIXELS / area);
    return [Math.max(2, Math.round(cssWidth * scale)), Math.max(2, Math.round(cssHeight * scale))];
  }
  function allocateSurface(width: number, height: number) {
    // The static tier submits one frame at DPR 1; 4x color+depth renderbuffers
    // would stay resident for the whole Lite session for that single frame.
    const count = tier.kind === "static" ? 0 : samples();
    try { return createSurface(width, height, count); }
    catch (error) { if (!count) throw error; return createSurface(width, height, 0); }
  }
  function replaceTargets() {
    const [width, height] = dimensions();
    let nextField: FieldResources | null = null, nextSurface: SurfaceResources | null = null;
    try {
      if (!field || field.grid !== tier.grid) nextField = createField(tier.grid);
      if (!surface || surface.width !== width || surface.height !== height) nextSurface = allocateSurface(width, height);
    } catch (error) { nextField?.scope.dispose(); nextSurface?.scope.dispose(); throw error; }
    if (nextField) { field?.scope.dispose(); field = nextField; }
    if (nextSurface) {
      surface?.scope.dispose(); surface = nextSurface;
      releaseBloom();
      canvas.width = width; canvas.height = height;
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }
  function clearQueries() { for (const query of pendingQueries) gl.deleteQuery(query); pendingQueries = []; }
  function clearFrameFence() {
    if (frameFence) gl.deleteSync(frameFence);
    frameFence = null;
  }
  function pollFrameComplete(): boolean {
    if (lost || terminal || disposed) return false;
    if (!frameFence) return true;
    try {
      const ready = gl.clientWaitSync(frameFence, 0, 0);
      if (ready === gl.TIMEOUT_EXPIRED) return false;
      if (ready !== gl.ALREADY_SIGNALED && ready !== gl.CONDITION_SATISFIED) throw new Error("World GPU fence wait failed");
      clearFrameFence();
      return true;
    } catch { fail(); return false; }
  }
  function releaseResources() {
    clearFrameFence(); pendingSimulationDt = 0; paletteDirty = false;
    lastSubmittedMaterial = "solid";
    clearQueries(); releaseParticlePrograms(); releaseParticles(); releaseBloom(); clearInteraction();
    surface?.scope.dispose(); field?.scope.dispose(); core?.scope.dispose();
    surface = null; field = null; core = null;
  }
  function rebuild() {
    capabilities.floatTargets = probeFloatTargets();
    timer = gl.getExtension("EXT_disjoint_timer_query_webgl2") as TimerExtension | null;
    core = createCore(); replaceTargets();
  }
  function fail() {
    if (terminal || disposed) return;
    terminal = true; releaseResources(); callbacks.onLost();
  }
  function onContextLost(event: Event) {
    event.preventDefault();
    if (disposed || terminal) return;
    lost = true; lossCount++; releaseResources();
    if (lossCount > 1) terminal = true;
    callbacks.onLost();
  }
  function onContextRestored() {
    if (disposed || terminal || !lost) return;
    try { rebuild(); lost = false; pointerStrength = 0; pointerTarget = null; lastHit = null; callbacks.onRestored(); }
    catch { fail(); }
  }
  try { rebuild(); }
  catch { releaseResources(); return null; }
  canvas.addEventListener("webglcontextlost", onContextLost);
  canvas.addEventListener("webglcontextrestored", onContextRestored);

  function uniform(p: Program, name: string) {
    if (!p.uniforms.has(name)) p.uniforms.set(name, gl.getUniformLocation(p.program, name));
    return p.uniforms.get(name)!;
  }
  function scalar(p: Program, name: string, value: number) { gl.uniform1f(uniform(p, name), value); }
  function vector2(p: Program, name: string, value: readonly [number, number]) { gl.uniform2f(uniform(p, name), value[0], value[1]); }
  function vector3(p: Program, name: string, value: RGB) { gl.uniform3fv(uniform(p, name), value); }
  function vector4(p: Program, name: string, value: readonly [number, number, number, number]) {
    gl.uniform4f(uniform(p, name), value[0], value[1], value[2], value[3]);
  }
  function bind(p: Program, name: string, texture: WebGLTexture, unit = 0) {
    gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, texture); gl.uniform1i(uniform(p, name), unit);
  }
  function fullscreen(p: Program, framebuffer: WebGLFramebuffer | null, width: number, height: number) {
    gl.bindVertexArray(core!.empty); gl.disable(gl.DEPTH_TEST); gl.disable(gl.CULL_FACE); gl.disable(gl.BLEND); gl.depthMask(true);
    gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer); gl.viewport(0, 0, width, height); gl.useProgram(p.program);
  }
  function pollGpu(): number | null {
    if (!timer) return null;
    if (gl.getParameter(timer.GPU_DISJOINT_EXT)) { clearQueries(); return null; }
    let value: number | null = null;
    while (pendingQueries.length && gl.getQueryParameter(pendingQueries[0], gl.QUERY_RESULT_AVAILABLE)) {
      const query = pendingQueries.shift()!;
      const nanoseconds = Number(gl.getQueryParameter(query, gl.QUERY_RESULT));
      if (Number.isFinite(nanoseconds) && nanoseconds >= 0) value = nanoseconds / 1e6;
      gl.deleteQuery(query);
    }
    return value;
  }
  function crystalUniforms(p: Program, frame: WorldFrame, lat: number, origin: [number, number], band: number, edge: number) {
    const crystal = visibleCrystal(frame);
    scalar(p, "uLat", lat); scalar(p, "uCry", crystal.cry); scalar(p, "uThaw", crystal.thaw); scalar(p, "uBand", band); scalar(p, "uEdge", edge);
    scalar(p, "uIsland", frame.island); scalar(p, "uMelt", meltAmount); scalar(p, "uMask", frame.mask);
    scalar(p, "uRingAmp", frame.ringAmp);
    vector2(p, "uOrigin", origin); vector2(p, "uMeltAt", meltAt);
  }
  function syncGlyphTexture(p: ParticleResources, frame: WorldFrame, camera: Camera, aspect: number): WebGLTexture | null {
    if (!frame.glyph.active || !frame.glyph.family) return null;
    if (!p.glyph) {
      p.glyph = ownTexture(p.scope);
      textureStorage(p.glyph, GLYPH_TEX_SIDE, GLYPH_TEX_SIDE, true, gl.NEAREST);
    }
    if (!p.glyphBuffer) p.glyphBuffer = new Float32Array(GLYPH_TEX_SLOTS * 4);
    if (p.glyphUploadId !== frame.glyph.id) {
      buildGlyphTargetBuffer(frame.glyph.family, camera, aspect, p.glyphBuffer,
        { viewHeightCss: cssHeight, terrainSpan: SPAN, terrainOffset: OFFSET });
      gl.bindTexture(gl.TEXTURE_2D, p.glyph);
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, GLYPH_TEX_SIDE, GLYPH_TEX_SIDE, gl.RGBA, gl.FLOAT, p.glyphBuffer);
      p.glyphUploadId = frame.glyph.id;
    }
    return p.glyph;
  }
  function simulate(frame: WorldFrame, dt: number, terrain: WebGLTexture,
    hit: [number, number] | null, velocity: [number, number], origin: [number, number], ring: number,
    camera: Camera, aspect: number) {
    const p = particles!, sim = p.programs.simulation;
    const glyphTex = syncGlyphTexture(p, frame, camera, aspect);
    const pass = (initialize: boolean) => {
      const from = p.targets[p.read], to = p.targets[1 - p.read];
      fullscreen(sim, to.framebuffer, p.side, p.side);
      bind(sim, "uPos", from.position); bind(sim, "uVel", from.velocity, 1);
      bind(sim, "uField", terrain, 2);
      bind(sim, "uGlyph", glyphTex ?? from.position, 3);
      scalar(sim, "uN", field!.grid); scalar(sim, "uS", p.side); scalar(sim, "uSpan", SPAN);
      scalar(sim, "uInitialize", Number(initialize)); scalar(sim, "uTime", frame.simTime); scalar(sim, "uDt", initialize ? 0 : Math.min(dt, 1 / 30));
      scalar(sim, "uMorphStart", frame.morph.start); scalar(sim, "uMorphDur", frame.morph.dur);
      scalar(sim, "uTransit", frame.morph.transit); scalar(sim, "uMeltP", meltAmount); scalar(sim, "uPtrOn", pointerStrength);
      scalar(sim, "uShockT", shockTime); scalar(sim, "uRing", ring);
      scalar(sim, "uGlyphActive", !initialize && glyphTex ? 1 : 0);
      scalar(sim, "uGlyphPull", frame.glyph.pull);
      scalar(sim, "uGlyphGlow", frame.glyph.glow);
      scalar(sim, "uGlyphDrop", frame.glyph.drop);
      vector2(sim, "uOffset", OFFSET); vector2(sim, "uPtr", hit ?? [99999, 99999]); vector2(sim, "uPtrVel", velocity);
      vector2(sim, "uMeltAtP", meltAt); vector2(sim, "uShockAt", shockAt); vector2(sim, "uOriginP", origin);
      gl.drawArrays(gl.TRIANGLES, 0, 3); p.read = 1 - p.read;
    };
    if (!p.initialized) { pass(true); p.initialized = true; }
    pass(false);
  }
  const weather = new Weather();
  const stage = new LaunchStage();
  let stagedAt = 0;
  function drawPasses(frame: WorldFrame, dt: number, mode: WorldWeather, cue: LaunchCue | "off" | null, wind: number) {
    let pointsSubmitted = false;
    const c = core!, f = field!, s = surface!;
    const animated = tier.kind === "animated";
    terrainTime += animated ? dt * frame.timeScale : 0;
    weather.step(frame.page === "home" ? mode : "clear", dt, animated, wind);
    const flash = weather.flash;
    // Fog closes in on the whole view as well as filling the valleys.
    const fogD = frame.fogD * (1 - .3 * weather.mist);
    const now = performance.now();
    // A gate left over from before the world slept must not fall down on waking.
    if (cue === "off" || frame.page !== "home" || (!cue && now - stagedAt > 500)) stage.reset();
    else stage.step(cue, dt, animated);
    stagedAt = now;
    const aspect = cssWidth / cssHeight;
    // The intro's camera push moves only the drawing camera. The island is seated
    // with the settled Home camera, so it stays put in world space and comes closer
    // with the terrain (and the character on it) instead of sliding under its seat.
    const homeCamera = makeCamera(frame.eye, frame.at, frame.fov, aspect);
    const dolly = Number.isFinite(frame.introDolly) ? frame.introDolly : 0;
    const camera = Math.abs(dolly) > 1e-6 ? makeCamera(dollyEye(frame.eye, frame.at, dolly), frame.at, frame.fov, aspect) : homeCamera;
    // Keep the departing island in world space while the content camera rises.
    // The island follows the stable Home seat, never the character's feet, so the
    // projected top published back to the character cannot feed its own anchor.
    const seat = islandSeat ?? anchor;
    if (frame.page === "home" || islandOrigin === null)
      islandOrigin = groundHit(homeCamera, aspect, seat[0], seat[1]) ?? [16, 6];
    const origin = islandOrigin;
    const top = projectPoint(camera, aspect, [origin[0], ISLAND_TOP_Y, origin[1]]);
    islandTop = top
      ? { x: (top[0] * .5 + .5) * cssWidth, y: (.5 - top[1] * .5) * cssHeight }
      : null;
    lastFrontMax = computeVisibleRadius(origin);
    // The gate and the fire keep their CSS size, like the character they stand beside.
    let stageCell = 0;
    if (stage.active && top) {
      const above = projectPoint(camera, aspect, [origin[0], ISLAND_TOP_Y + 1, origin[1]]);
      const unit = above ? (above[1] - top[1]) * .5 * cssHeight : 0;
      stageCell = unit > 0 ? stage.cell / unit : 0;
    }
    // The intro's landing ring is a broader wave than the launch frontier.
    const band = (SPAN / f.grid) * MOTION.world.bandCells * (1 + .7 * (Number.isFinite(frame.ringGlow) ? frame.ringGlow : 0));
    const pointerInteractive = animated && frame.page === "home";
    const hit = pointerInteractive && pointer ? groundHit(camera, aspect, pointer[0], pointer[1]) : null;
    if (!pointerInteractive) {
      pointerStrength = 0;
      pointerTarget = null;
    } else {
      const step = dt / .12;
      if (hit) {
        pointerTarget = hit;
        pointerStrength = Math.min(1, pointerStrength + step);
      } else {
        pointerStrength = Math.max(0, pointerStrength - step);
        if (pointerStrength <= 0) pointerTarget = null;
      }
    }
    const growthActive = frame.cry > 0 && (frame.front < frame.frontMax - .25 || frame.ringAmp > .01 || frame.thaw > .01);
    let edge = band;
    if (animated) {
      const growthTarget = growthActive ? Math.max(band, (SPAN / f.grid) * MOTION.world.bandCells * 8) : band;
      if (!(growthEdge > 0)) growthEdge = band;
      growthEdge += (growthTarget - growthEdge) * (1 - Math.exp(-dt * MOTION.world.settleRate));
      edge = Math.max(.1, growthEdge);
    } else growthEdge = band;
    const ring = visibleRingRadius(frame, edge, band);
    if (!animated) clearInteraction(true);
    else if (!pointerInteractive) clearPointerInteraction(true);
    let lat = particleMaterialAllowed() && frame.lat > LATTICE_EPSILON ? Math.min(1, frame.lat) : 0;
    if (lat > 0 && !particles) {
      try { particles = createParticles(tier.particleSide); }
      catch { capabilities.floatTargets = false; releaseParticles(); clearInteraction(); lat = 0; }
    } else if (lat === 0 && particles) releaseParticles();
    actualMaterial = lat > 0 ? "lattice" : "solid";
    if (lat > 0) {
      if (pointerInteractive) {
        if (holding) { holdTime += dt; if (hit) meltAt = hit; }
        const goal = holding && holdTime > .22 ? Math.min(1, (holdTime - .22) / .9) : 0;
        meltAmount += (goal - meltAmount) * Math.min(1, dt * (goal > meltAmount ? 5 : 3));
      }
      if (pendingShock) {
        const at = groundHit(camera, aspect, pendingShock[0], pendingShock[1]);
        if (at) { shockAt = at; shockTime = frame.simTime; }
        pendingShock = null;
      }
    } else clearInteraction(!pointerInteractive);
    const velocity: [number, number] = hit && lastHit && dt > 0 ? [(hit[0] - lastHit[0]) / Math.max(dt, .008), (hit[1] - lastHit[1]) / Math.max(dt, .008)] : [0, 0];
    const speed = Math.hypot(...velocity);
    if (speed > 60) { velocity[0] *= 60 / speed; velocity[1] *= 60 / speed; }
    lastHit = hit;
    const renderedHit = hit ?? (pointerStrength > 0 ? pointerTarget : null);
    const active = paletteBlender.current();
    const hazeMix = frame.profile * .8 + (1 - frame.profile * .8) * lat;
    const haze: RGB = active.light ? active.haze : active.haze.map((value, index) => value + (active.ink[index] - value) * hazeMix) as unknown as RGB;
    const from = f.targets[f.read], to = f.targets[1 - f.read];

    fullscreen(c.terrain, to.framebuffer, f.grid, f.grid);
    bind(c.terrain, "uPrev", from.texture);
    scalar(c.terrain, "uCloud", weather.cloud);
    scalar(c.terrain, "uCloudClock", weather.drift);
    scalar(c.terrain, "uGrey", weather.grey);
    if (weather.cloud > 0 && weather.cloud < 1) {
      gl.uniformMatrix4fv(uniform(c.terrain, "uWeatherVP"), false, camera.viewProj);
    }
    scalar(c.terrain, "uT", terrainTime); scalar(c.terrain, "uProfile", frame.profile);
    scalar(c.terrain, "uFront", animated ? ring : 0); scalar(c.terrain, "uRingAmp", animated ? frame.ringAmp : 0);
    scalar(c.terrain, "uBand", band); scalar(c.terrain, "uPtrOn", pointerStrength);
    scalar(c.terrain, "uDecay", pointerInteractive ? Math.pow(.16, dt) : 0); scalar(c.terrain, "uN", f.grid); scalar(c.terrain, "uSpan", SPAN);
    vector2(c.terrain, "uPtr", renderedHit ?? [99999, 99999]); vector2(c.terrain, "uOrigin", origin as [number, number]);
    vector2(c.terrain, "uOffset", OFFSET); vector2(c.terrain, "uSunXZ", [SUN[0] / SUN_XZ_LENGTH, SUN[2] / SUN_XZ_LENGTH]);
    gl.drawArrays(gl.TRIANGLES, 0, 3); f.read = 1 - f.read;

    if (lat > 0) simulate(frame, dt, to.texture, renderedHit, velocity, origin, ring, camera, aspect);

    fullscreen(c.sky, s.drawFramebuffer, s.width, s.height);
    gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    const deviceScaleX = s.width / cssWidth, deviceScaleY = s.height / cssHeight;
    // Integer device-pixel pitch: a 22 CSS px cell is 28 device px at DPR 1.25,
    // 33 at 1.5 and 44 at 2 (or the area-capped scale), never a fractional edge.
    const dotPitch = Math.max(1, Math.round(dotPitchCss * deviceScaleX));
    const dotRadius = Math.max(1, Math.round(dotSizeCss * deviceScaleX)) * .5;
    const quiet = quietBand
      ? [
        quietBand.x * deviceScaleX,
        quietBand.y * deviceScaleY,
        (quietBand.x + quietBand.width) * deviceScaleX,
        (quietBand.y + quietBand.height) * deviceScaleY,
      ] as const
      : [0, 0, 0, 0] as const;
    vector3(c.sky, "uHaze", haze); vector3(c.sky, "uInk", active.ink); vector3(c.sky, "uPoint", active.point);
    scalar(c.sky, "uHorizon", frame.horizon); scalar(c.sky, "uDots", lat * frame.runDim);
    scalar(c.sky, "uCloudCover", weather.cloud);
    scalar(c.sky, "uCloudClock", weather.drift);
    vector3(c.sky, "uAccent", active.accent);
    scalar(c.sky, "uFall", weather.fall); scalar(c.sky, "uFrost", weather.frost);
    scalar(c.sky, "uGrey", weather.grey); scalar(c.sky, "uMist", weather.mist);
    scalar(c.sky, "uLightning", flash); scalar(c.sky, "uStrike", weather.strike % 97);
    scalar(c.sky, "uAspect", aspect);
    scalar(c.sky, "uDotPitch", dotPitch); scalar(c.sky, "uDotR", dotRadius);
    vector4(c.sky, "uQuietBand", quiet);
    scalar(c.sky, "uCanvasH", s.height); scalar(c.sky, "uLight", Number(active.light));
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.enable(gl.DEPTH_TEST); gl.enable(gl.CULL_FACE); gl.cullFace(gl.BACK); gl.frontFace(gl.CCW);
    gl.bindVertexArray(c.cubes); gl.useProgram(c.voxel.program);
    bind(c.voxel, "uField", to.texture); gl.uniformMatrix4fv(uniform(c.voxel, "uVP"), false, camera.viewProj);
    scalar(c.voxel, "uN", f.grid); scalar(c.voxel, "uSpan", SPAN); crystalUniforms(c.voxel, frame, lat, origin, band, edge);
    scalar(c.voxel, "uFront", ring); scalar(c.voxel, "uCharge", frame.charge);
    vector2(c.voxel, "uOffset", OFFSET);
    vector3(c.voxel, "uEye", frame.eye); vector3(c.voxel, "uAccent", active.accent); vector3(c.voxel, "uSun", SUN);
    vector3(c.voxel, "uHaze", haze); vector3(c.voxel, "uInk", active.ink); vector3(c.voxel, "uPoint", active.point);
    vector3(c.voxel, "uAmbient", active.ambient ?? active.haze);
    vector3(c.voxel, "uWarm", active.warm ?? DEFAULT_WARM);
    vector3(c.voxel, "uCold", active.cold ?? DEFAULT_COLD);
    scalar(c.voxel, "uExposure", frame.exposure); scalar(c.voxel, "uFogD", fogD); scalar(c.voxel, "uDim", frame.dim * (1 - .7 * lat));
    scalar(c.voxel, "uLight", Number(active.light));
    scalar(c.voxel, "uPaperInk", frame.paperInk);
    scalar(c.voxel, "uMist", weather.mist); scalar(c.voxel, "uMistClock", weather.drift); scalar(c.voxel, "uLightning", flash);
    const fireLit = stage.fireLight > stage.gateLight, stageLight = stageCell > 0 && c.stage !== null ? Math.max(stage.fireLight, stage.gateLight) : 0;
    const lamp = fireLit ? STAGE_CAMP : STAGE_GATE;
    vector4(c.voxel, "uStage", [origin[0] + lamp[0] * stageCell, origin[1] + lamp[2] * stageCell,
      Math.max(.01, (fireLit ? 6 : 7) * stageCell), stageLight]);
    vector3(c.voxel, "uStageTint", fireLit ? STAGE_FIRE : active.accent);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, 30, f.grid * f.grid);
    if (animated && frame.terrainFlip) {
      // The same field, program and mesh draw just the rolling top cells.
      // The long column skirts stay closed, including on steep ridges.
      const band = terrainFlipBand(frame.terrainFlip, f.grid);
      vector4(c.voxel, "uFlip", band.uniform);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 36, band.count);
      vector4(c.voxel, "uFlip", [0, 0, 0, 0]);
    }

    if (lat > 0 && particles) {
      const p = particles, points = p.programs.points, state = p.targets[p.read];
      gl.bindVertexArray(c.empty); gl.disable(gl.CULL_FACE); gl.depthMask(false); gl.enable(gl.BLEND);
      // Paper points are straight-alpha ink over a premultiplied, partly transparent
      // sky: blend colour by source alpha but alpha with ONE, so the page under the
      // canvas is covered exactly as much as the ink is opaque.
      if (active.light) gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      else gl.blendFunc(gl.ONE, gl.ONE);
      gl.useProgram(points.program);
      bind(points, "uPos", state.position); bind(points, "uVel", state.velocity, 1); bind(points, "uField", to.texture, 2);
      gl.uniformMatrix4fv(uniform(points, "uVP"), false, camera.viewProj);
      vector3(points, "uEye", frame.eye); vector2(points, "uOffset", OFFSET);
      scalar(points, "uN", f.grid); scalar(points, "uS", p.side); scalar(points, "uSpan", SPAN);
      scalar(points, "uDpr", s.width / cssWidth); scalar(points, "uFogD", fogD); scalar(points, "uRunDim", frame.runDim);
      vector2(points, "uCssSize", [cssWidth, cssHeight]);
      scalar(points, "uPointGain", frame.pointGain); scalar(points, "uHome", frame.home);
      vector3(points, "uPoint", active.point); vector3(points, "uAccent", active.accent);
      vector3(points, "uAmbient", active.ambient ?? active.haze);
      scalar(points, "uLight", Number(active.light));
      scalar(points, "uCloud", weather.cloud);
      scalar(points, "uMist", weather.mist); scalar(points, "uMistClock", weather.drift); scalar(points, "uLightning", flash);
      scalar(points, "uPaperInk", frame.paperInk); scalar(points, "uFront", ring);
      scalar(points, "uRingGlow", Number.isFinite(frame.ringGlow) ? frame.ringGlow : 0);
      crystalUniforms(points, frame, lat, origin, band, edge); gl.drawArrays(gl.POINTS, 0, p.side * p.side);
      pointsSubmitted = true;
      gl.disable(gl.BLEND); gl.depthMask(true);
    }

    if (stageCell > 0) {
      const staged = ensureStage(c);
      if (staged) {
        const p = staged.program, seated = (at: Vec3): RGB =>
          [origin[0] / stageCell + at[0], ISLAND_TOP_Y / stageCell + at[1], origin[1] / stageCell + at[2]];
        gl.useProgram(p.program); gl.bindVertexArray(staged.blocks);
        gl.enable(gl.DEPTH_TEST); gl.enable(gl.CULL_FACE);
        gl.uniformMatrix4fv(uniform(p, "uVP"), false, camera.viewProj);
        vector3(p, "uSeat", seated(STAGE_GATE)); vector3(p, "uCamp", seated(STAGE_CAMP));
        bind(p, "uField", to.texture); vector2(p, "uOffset", OFFSET); scalar(p, "uN", f.grid); scalar(p, "uSpan", SPAN);
        scalar(p, "uCell", stageCell); scalar(p, "uTime", stage.time);
        scalar(p, "uBuild", stage.gateVisible ? stage.build : -1e3);
        scalar(p, "uRelease", stage.release); scalar(p, "uFall", stage.fall);
        scalar(p, "uFire", stage.fire); scalar(p, "uDouse", stage.douse);
        vector3(p, "uAccent", active.accent); vector3(p, "uPoint", active.point); vector3(p, "uInk", active.ink);
        vector3(p, "uWarm", active.warm ?? DEFAULT_WARM); vector3(p, "uCold", active.cold ?? DEFAULT_COLD);
        vector3(p, "uSun", SUN); scalar(p, "uLight", Number(active.light));
        scalar(p, "uExposure", frame.exposure); scalar(p, "uPaperInk", frame.paperInk);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 36, staged.count);
      }
    }

    if (weather.rain || weather.snow) {
      // Clear weather and the static tiers never allocate this program. A
      // driver refusing it must not take the world or the launch effect down.
      if (c.weather === undefined) {
        try { c.weather = program(c.scope, WEATHER_VERTEX, WEATHER_FRAGMENT); }
        catch { c.weather = null; }
      }
      const p = c.weather;
      if (p) {
        gl.useProgram(p.program);
        gl.bindVertexArray(c.cubes);
        gl.enable(gl.CULL_FACE);
        gl.depthMask(false);
        gl.enable(gl.BLEND);
        gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
        bind(p, "uField", to.texture);
        gl.uniformMatrix4fv(uniform(p, "uVP"), false, camera.viewProj);
        vector2(p, "uOffset", OFFSET);
        scalar(p, "uN", f.grid); scalar(p, "uSpan", SPAN);
        scalar(p, "uFall", weather.fall); scalar(p, "uFrost", weather.frost);
        scalar(p, "uSleet", weather.sleet); scalar(p, "uHeavy", weather.heavy); scalar(p, "uWind", weather.wind);
        scalar(p, "uTime", weather.time); scalar(p, "uLat", lat);
        scalar(p, "uLight", Number(active.light));
        vector3(p, "uEye", frame.eye); vector3(p, "uInk", active.ink);
        vector3(p, "uAccent", active.accent); vector3(p, "uPoint", active.point);
        const usual = f.grid <= 110 ? 350 : 760;
        const count = weather.heavy ? Math.round(usual * 2.2) : usual;
        // Flakes are single cubes that hang for seconds, so a blizzard can hold many more.
        const flakes = weather.heavy ? usual * 5 : usual;
        scalar(p, "uCount", usual);
        if (weather.rain) {
          scalar(p, "uSnow", 0);
          gl.drawArraysInstanced(gl.TRIANGLES, 0, 36, count * 3);
        }
        if (weather.snow) {
          scalar(p, "uSnow", 1);
          gl.drawArraysInstanced(gl.TRIANGLES, 0, 36, flakes);
        }
        gl.disable(gl.BLEND); gl.depthMask(true);
      }
    }

    if (s.multisampled) {
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, s.drawFramebuffer); gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, s.scene.framebuffer);
      gl.blitFramebuffer(0, 0, s.width, s.height, 0, 0, s.width, s.height, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    }
    const bloomAmount = active.light ? 0 : frame.bloom;
    let activeBloom: BloomResources | null = null;
    if (bloomAmount > 0) {
      activeBloom = ensureBloom(s.width, s.height);
      const [a, b] = activeBloom.targets;
      fullscreen(c.threshold, a.framebuffer, a.width, a.height); bind(c.threshold, "uTex", s.scene.texture); gl.drawArrays(gl.TRIANGLES, 0, 3);
      for (let index = 0; index < 4; index++) {
        const horizontal = index % 2 === 0, spread = 1 + (index >> 1);
        fullscreen(c.blur, horizontal ? b.framebuffer : a.framebuffer, a.width, a.height);
        bind(c.blur, "uTex", horizontal ? a.texture : b.texture);
        vector2(c.blur, "uDir", horizontal ? [spread / a.width, 0] : [0, spread / a.height]); gl.drawArrays(gl.TRIANGLES, 0, 3);
      }
    } else if (bloom) {
      releaseBloom();
    }
    fullscreen(c.composite, null, s.width, s.height);
    gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT);
    bind(c.composite, "uTex", s.scene.texture); bind(c.composite, "uBloom", activeBloom ? activeBloom.targets[0].texture : s.scene.texture, 1);
    scalar(c.composite, "uAmt", bloomAmount); scalar(c.composite, "uFlash", animated && !active.light ? frame.flash : 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.activeTexture(gl.TEXTURE0); gl.bindVertexArray(null);
    return pointsSubmitted;
  }
  return {
    capabilities,
    get material(): WorldMaterial { return lastSubmittedMaterial; },
    get melt() { return meltAmount; },
    get frontMax() { return lastFrontMax; },
    resize(width, height, dpr) {
      cssWidth = Number.isFinite(width) && width > 0 ? width : 2;
      cssHeight = Number.isFinite(height) && height > 0 ? height : 2;
      requestedDpr = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
      islandTop = null;
      if (!lost && !terminal && !disposed) try { replaceTargets(); } catch { fail(); }
    },
    setTier(next) {
      tier = { ...next };
      if (!particleMaterialAllowed() || particles?.side !== next.particleSide) releaseParticles();
      if (!particleMaterialAllowed()) clearInteraction();
      if (!lost && !terminal && !disposed) try { replaceTargets(); } catch { fail(); }
    },
    setPalette(next, immediate = false) {
      paletteBlender.setTarget(next, !immediate && hasDrawnPalette && tier.kind === "animated");
      palette = next;
      paletteDirty = true;
    },
    get islandTop() { return islandTop ? { ...islandTop } : null; },
    setAnchor(ndc) { anchor = [...ndc]; },
    setIslandSeat(ndc) { islandSeat = ndc ? [...ndc] : null; islandTop = null; },
    setQuietBand(rect) { quietBand = rect ? { ...rect } : null; },
    setPointer(ndc) { pointer = ndc ? [...ndc] : null; pointerMovedAt = performance.now(); },
    press(ndc) {
      if (!particleMaterialAllowed() || lost || terminal || disposed) return;
      pointer = [...ndc]; pointerMovedAt = performance.now(); holding = true; holdTime = 0;
    },
    release() { holding = false; holdTime = 0; },
    shock(ndc) {
      if (particleMaterialAllowed() && !lost && !terminal && !disposed) pendingShock = [...ndc];
    },
    draw(frame, dtSeconds, mode = "clear", cue = null, wind = 0) {
      if (lost || terminal || disposed || !core || !field || !surface || tier.kind === "css") return { cpuMs: 0, gpuMs: null, submitted: false, pointsSubmitted: false };
      const started = performance.now();
      let gpuMs: number | null = null, query: WebGLQuery | null = null;
      let submitted = false, pointsSubmitted = false;
      pendingSimulationDt = tier.kind === "animated"
        ? Math.min(.05, pendingSimulationDt + (Number.isFinite(dtSeconds) ? Math.max(0, Math.min(.05, dtSeconds)) : 0)) : 0;
      try {
        if (frameFence) {
          if (tier.kind === "animated" && !paletteDirty) {
            if (!pollFrameComplete()) return { cpuMs: Math.max(0, performance.now() - started), gpuMs: null, submitted: false, pointsSubmitted: false };
          } else {
            // Static paints and live palette updates are mandatory immediate
            // draws so a stale theme never flashes while waiting on a fence.
            clearFrameFence();
          }
        }
        paletteDirty = false;
        gpuMs = pollGpu();
        if (timer && pendingQueries.length < 4) {
          query = gl.createQuery();
          if (query) gl.beginQuery(timer.TIME_ELAPSED_EXT, query);
        }
        const dt = pendingSimulationDt; pendingSimulationDt = 0;
        hasDrawnPalette = true;
        paletteBlender.advance(dt, tier.kind === "animated");
        pointsSubmitted = drawPasses(frame, dt, mode, cue, wind);
        if (query && timer) { gl.endQuery(timer.TIME_ELAPSED_EXT); pendingQueries.push(query); query = null; }
        frameFence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
        if (!frameFence) throw new Error("World GPU fence allocation failed");
        gl.flush();
        submitted = true;
      } catch {
        pointsSubmitted = false;
        if (query && timer) { gl.endQuery(timer.TIME_ELAPSED_EXT); gl.deleteQuery(query); }
        fail();
      }
      const valid = submitted && !lost && !gl.isContextLost();
      if (valid) lastSubmittedMaterial = actualMaterial;
      return { cpuMs: Math.max(0, performance.now() - started), gpuMs, submitted: valid, pointsSubmitted: pointsSubmitted && valid };
    },
    pollFrameComplete,
    prewarmSlice(slice) {
      if (lost || terminal || disposed || !core || tier.kind !== "animated") return "unavailable";
      // The six core programs link in rebuild() and uniform branches (uLight,
      // uShockT/uRing, uMorph*) never create programs. The lazy particle pair
      // and the launch stage are left: linked here, the first click on Launch
      // never waits for a shader. After that a slice makes no GL call.
      const particlesReady = Boolean(particlePrograms) || !particleMaterialAllowed();
      if (particlesReady && core.stage !== undefined) return "done";
      if (gl.isContextLost()) return "unavailable";
      if (particlesReady) { ensureStage(core); return "done"; }
      try {
        // One link per idle slice: the simulation first, then the points.
        if (slice === 0) { linkParticleSimulation(); return "continue"; }
        ensureParticlePrograms();
      } catch {
        // Opportunistic: the next lattice frame links again and reports a
        // failure exactly as it did before the prewarm existed.
        releaseParticlePrograms();
        return "done";
      }
      return "continue";
    },
    dispose(releaseContext = false) {
      if (disposed) return;
      disposed = true;
      canvas.removeEventListener("webglcontextlost", onContextLost); canvas.removeEventListener("webglcontextrestored", onContextRestored);
      releaseResources();
      if (releaseContext) {
        gl.getExtension("WEBGL_lose_context")?.loseContext();
        canvas.width = 0;
        canvas.height = 0;
      }
    },
  };
}
