// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { createWorldRenderer, visibleRingRadius } from "./renderer";
import { createWorldDirector } from "./worldDirector";
import { TERRAIN_FLIP_MS, terrainFlipBand } from "./terrainFlip";
import type { Tier } from "./qualityTier";
import { STAGE_VERTEX, type LaunchCue } from "./launchStage";

type Handle = { kind: string; id: number };
type VoxelDraw = { vertex: string; fragment: string; uniforms: Map<string, number> };
function glBoundary(options: { float?: boolean; floatComplete?: boolean; timer?: boolean; shaderFailureAt?: number } = {}) {
  let sequence = 0, enumSequence = 1;
  const constants = new Map<string, number>();
  const live = new Set<Handle>();
  const textures: number[][] = [], instances: number[] = [];
  const floatSizes: number[][] = [], pointCounts: number[] = [], blends: number[][] = [];
  const passes: { mrt: boolean; width: number; uniforms: Map<string, number>; field: Handle | undefined }[] = [];
  const uniforms = new Map<string, number>();
  const programUniforms = new Map<Handle, Map<string, number>>();
  const shaderTypes = new Map<Handle, number>(), shaderSources = new Map<Handle, string>();
  const linkedSources = new Map<Handle, { vertex: string; fragment: string }>();
  const voxelDraws: VoxelDraw[] = [];
  let currentProgram: Handle | null = null;
  const vectors = new Map<string, number[]>();
  const textureSizes = new Map<Handle, number[]>(), framebufferTextures = new Map<Handle, Map<number, Handle>>();
  const boundTextures = new Map<number, Handle>();
  const attached = new Map<Handle, Set<Handle>>(), errors: string[] = [];
  const waits: { sync: Handle; flags: number; timeout: number }[] = [];
  const fences: { handle: Handle; passes: number }[] = [];
  let waitStatus = "ALREADY_SIGNALED", flushes = 0;
  let compiled = 0;
  let failShader = false, failFramebuffer = false, floatAttachment = false;
  let currentInternalFormat = 0;
  let boundTexture: Handle, boundFramebuffer: Handle | null = null, textureUnit = 0, failLargeFloat = false;
  const create = (kind: string) => { const handle = { kind, id: ++sequence }; live.add(handle); return handle; };
  const remove = (handle: Handle | null) => { if (handle) { expect(live.has(handle)).toBe(true); live.delete(handle); } };
  const noOp = () => {};
  const methods: Record<string, unknown> = {
    createShader: (type: number) => { const shader = create("shader"); shaderTypes.set(shader, type); return shader; }, deleteShader: remove,
    createProgram: () => create("program"), deleteProgram: remove,
    createTexture: () => create("texture"), deleteTexture: remove,
    createFramebuffer: () => { floatAttachment = false; return create("framebuffer"); }, deleteFramebuffer: remove,
    createRenderbuffer: () => create("renderbuffer"), deleteRenderbuffer: remove,
    createBuffer: () => create("buffer"), deleteBuffer: remove,
    createVertexArray: () => create("vao"), deleteVertexArray: remove,
    createQuery: () => create("query"), deleteQuery: remove,
    fenceSync: () => { const handle = create("sync"); fences.push({ handle, passes: passes.length }); return handle; },
    clientWaitSync: (sync: Handle, flags: number, timeout: number) => { expect(live.has(sync)).toBe(true); waits.push({ sync, flags, timeout }); return constant(waitStatus); },
    deleteSync: remove,
    flush: () => { flushes++; },
    getExtension: (name: string) => name === "EXT_color_buffer_float" ? options.float ? {} : null
      : name === "EXT_disjoint_timer_query_webgl2" && options.timer ? { TIME_ELAPSED_EXT: 9001, GPU_DISJOINT_EXT: 9002 } : null,
    getParameter: (name: number) => name === constant("MAX_TEXTURE_SIZE") || name === constant("MAX_RENDERBUFFER_SIZE") ? 4096
      : name === 9002 ? false : name === constant("MAX_SAMPLES") ? 4 : 0,
    getInternalformatParameter: () => new Int32Array([4, 2, 1]),
    getShaderParameter: () => !failShader && ++compiled !== options.shaderFailureAt,
    getProgramParameter: () => true,
    getShaderInfoLog: () => "injected shader compilation failure",
    getProgramInfoLog: () => "injected program link failure",
    getUniformLocation: (program: Handle, name: string) => ({ program, name }),
    shaderSource: (shader: Handle, source: string) => shaderSources.set(shader, source),
    linkProgram: (program: Handle) => {
      const sources = { vertex: "", fragment: "" };
      for (const shader of attached.get(program) ?? []) {
        if (shaderTypes.get(shader) === constant("VERTEX_SHADER")) sources.vertex = shaderSources.get(shader) ?? "";
        if (shaderTypes.get(shader) === constant("FRAGMENT_SHADER")) sources.fragment = shaderSources.get(shader) ?? "";
      }
      linkedSources.set(program, sources);
    },
    useProgram: (program: Handle | null) => { currentProgram = program; },
    attachShader: (program: Handle, shader: Handle) => {
      if (!attached.has(program)) attached.set(program, new Set());
      attached.get(program)!.add(shader);
    },
    detachShader: (program: Handle, shader: Handle) => {
      if (!attached.get(program)?.delete(shader)) errors.push("INVALID_OPERATION: shader was not attached");
    },
    uniform1f: (location: { program: Handle; name: string }, value: number) => {
      expect(currentProgram).toBe(location.program);
      uniforms.set(location.name, value);
      if (!programUniforms.has(location.program)) programUniforms.set(location.program, new Map());
      programUniforms.get(location.program)!.set(location.name, value);
    },
    uniform2f: (location: { name: string }, x: number, y: number) => vectors.set(location.name, [x, y]),
    uniform3fv: (location: { name: string }, value: Iterable<number>) => vectors.set(location.name, Array.from(value)),
    uniform4f: (location: { name: string }, x: number, y: number, z: number, w: number) => vectors.set(location.name, [x, y, z, w]),
    activeTexture: (unit: number) => { textureUnit = unit - constant("TEXTURE0"); },
    bindTexture: (_target: number, texture: Handle) => { boundTexture = texture; boundTextures.set(textureUnit, texture); },
    bindFramebuffer: (_target: number, framebuffer: Handle | null) => { boundFramebuffer = framebuffer; },
    texImage2D: (_target: number, _level: number, internal: number, width: number, height: number) => {
      currentInternalFormat = internal; textures.push([width, height]);
      textureSizes.set(boundTexture, [width, height]);
      if (internal === constant("RGBA32F")) floatSizes.push([width, height]);
    },
    framebufferTexture2D: (_target: number, attachment: number, _textureTarget: number, texture: Handle) => {
      floatAttachment ||= currentInternalFormat === constant("RGBA32F");
      if (!framebufferTextures.has(boundFramebuffer!)) framebufferTextures.set(boundFramebuffer!, new Map());
      framebufferTextures.get(boundFramebuffer!)!.set(attachment, texture);
    },
    checkFramebufferStatus: () => failFramebuffer || (floatAttachment && options.floatComplete === false) ||
      (failLargeFloat && [...(framebufferTextures.get(boundFramebuffer!)?.values() ?? [])].some(texture => (textureSizes.get(texture)?.[0] ?? 0) > 2) && floatAttachment) ? 0 : constant("FRAMEBUFFER_COMPLETE"),
    drawArrays: (mode: number, _first: number, count: number) => {
      if (mode === constant("POINTS")) pointCounts.push(count);
      const attachments = framebufferTextures.get(boundFramebuffer!);
      const width = attachments?.size ? textureSizes.get(attachments.values().next().value!)?.[0] ?? 0 : 0;
      passes.push({ mrt: (attachments?.size ?? 0) === 2, width, uniforms: new Map(uniforms), field: boundTextures.get(2) });
    },
    blendFunc: (source: number, destination: number) => blends.push([source, destination]),
    blendFuncSeparate: (sourceRgb: number, destinationRgb: number, sourceAlpha: number, destinationAlpha: number) =>
      blends.push([sourceRgb, destinationRgb, sourceAlpha, destinationAlpha]),
    drawArraysInstanced: (_mode: number, _first: number, _count: number, count: number) => {
      instances.push(count);
      const sources = linkedSources.get(currentProgram!);
      if (!sources) throw new Error("Instanced draw has no linked shader program");
      voxelDraws.push({ ...sources, uniforms: new Map(programUniforms.get(currentProgram!)) });
    },
    getQueryParameter: (_query: Handle, name: number) => name === constant("QUERY_RESULT_AVAILABLE") ? true : 2_500_000,
    getError: () => constant("NO_ERROR"), isContextLost: () => false,
  };
  for (const name of ["compileShader", "texParameteri", "texSubImage2D",
    "drawBuffers", "bindRenderbuffer", "renderbufferStorageMultisample", "renderbufferStorage", "framebufferRenderbuffer",
    "bindBuffer", "bufferData", "bindVertexArray", "enableVertexAttribArray", "vertexAttribPointer", "vertexAttribDivisor", "uniform1i",
    "uniformMatrix4fv", "viewport", "clearColor", "clear", "enable", "disable",
    "depthMask", "cullFace", "frontFace", "blitFramebuffer", "beginQuery", "endQuery"]) methods[name] = noOp;
  function constant(name: string) { if (!constants.has(name)) constants.set(name, enumSequence++); return constants.get(name)!; }
  const gl = new Proxy(methods, { get: (target, name: string) => /^[A-Z][A-Z_0-9]+$/.test(name) ? constant(name) : target[name] }) as unknown as WebGL2RenderingContext;
  return { gl, live, textures, instances, floatSizes, pointCounts, blends, passes, uniforms, voxelDraws, vectors, errors, waits, fences,
    wait: (status: string) => { waitStatus = status; }, flushCount: () => flushes,
    failShader: () => { failShader = true; }, failFramebuffer: () => { failFramebuffer = true; },
    failLargeFloat: () => { failLargeFloat = true; } };
}
const fullTier: Tier = { kind: "animated", grid: 160, particleSide: 256, dprCap: 1.5, forceSolid: false };
const frame = () => createWorldDirector({ phase: "idle", fraction: null, page: "home", scene: "horizon", material: "lattice" }).step(0, 0);
function mount(options: Parameters<typeof glBoundary>[0] = {}) {
  const boundary = glBoundary(options);
  const canvas = document.createElement("canvas");
  vi.spyOn(canvas, "getContext").mockReturnValue(boundary.gl);
  const callbacks = { onLost: vi.fn(), onRestored: vi.fn() };
  const renderer = createWorldRenderer(canvas, callbacks);
  return { ...boundary, canvas, callbacks, renderer };
}
afterEach(() => vi.restoreAllMocks());

// Exercise the scalar expression actually submitted to GL, rather than a copy
// of the production lighting formula. Full GLSL compilation/rendering remains
// covered by the native browser gate; this probe supplies GLSL scalar builtins.
function voxelLighting(draw: VoxelDraw, incoming: number, island: number, theme = draw.uniforms.get("uLight")): number {
  const expression = /\bvLit\s*=\s*(max\([^;]+\))\s*;/.exec(draw.vertex)?.[1];
  if (!expression) throw new Error("Submitted voxel shader has no island-lighting expression");
  const evaluate = new Function("vLit", "uLight", "uLat", "isl", "max", "mix", `return (${expression});`) as
    (incoming: number, theme: number | undefined, lattice: number | undefined, island: number,
      max: typeof Math.max, mix: (left: number, right: number, amount: number) => number) => number;
  return evaluate(incoming, theme, draw.uniforms.get("uLat"), island, Math.max,
    (left, right, amount) => left * (1 - amount) + right * amount);
}

// These fragment operations are component-wise, so one scalar evaluation per
// channel runs the submitted expressions without copying their coefficients.
// Native GPU acceptance still covers compilation and the complete pipeline.
function voxelAlbedo(draw: VoxelDraw, incoming: [number, number, number], island: number): number[] {
  const expression = /\balb\s*=\s*(max\(alb,[^;]+\))\s*;/.exec(draw.fragment)?.[1];
  if (!expression) throw new Error("Submitted voxel fragment has no island albedo floor");
  return incoming.map((channel, index) => {
    const evaluate = new Function("alb", "uLat", "vIsland", "vec3", "max", `return (${expression});`);
    return evaluate(channel, draw.uniforms.get("uLat"), island,
      (...components: number[]) => components.length === 1 ? components[0] : components[index], Math.max) as number;
  });
}

function voxelExposedHighlight(draw: VoxelDraw, incoming: number, exposure = draw.uniforms.get("uExposure"), theme = draw.uniforms.get("uLight")): number {
  const operations = /\bcol\s*\*=\s*uExposure;[\s\S]*?(?=\bcol\s*=\s*mix\(col,\s*col\s*\*\s*\.55)/.exec(draw.fragment)?.[0];
  if (!operations) throw new Error("Submitted voxel fragment has no exposure-to-charge operations");
  const evaluate = new Function("col", "uExposure", "uLight", "max", "min", "mix",
    `${operations.replace(/\bvec3\b/g, "let")} return col;`);
  return evaluate(incoming, exposure, theme, Math.max, Math.min,
    (left: number, right: number, amount: number) => left * (1 - amount) + right * amount) as number;
}

function voxelDepth(draw: VoxelDraw, size: number, mask: number, crystallized: number): number {
  const expression = /\bfloat\s+depth\s*=\s*([^;]+);/.exec(draw.vertex)?.[1];
  if (!expression) throw new Error("Submitted voxel vertex shader has no column depth expression");
  const evaluate = new Function("s", "m", "crE", "uLat", "mix", `return (${expression});`);
  return evaluate(size, mask, crystallized, draw.uniforms.get("uLat"),
    (left: number, right: number, amount: number) => left * (1 - amount) + right * amount) as number;
}

function floatUniformPrecision(source: string, name: string, stageDefault: string): string | undefined {
  const defaultPrecision = /\bprecision\s+(lowp|mediump|highp)\s+float\s*;/.exec(source)?.[1] ?? stageDefault;
  for (const declaration of source.matchAll(/\buniform\s+(?:(lowp|mediump|highp)\s+)?float\s+([^;]+);/g)) {
    if (declaration[2].split(",").some(variable => variable.trim() === name)) return declaration[1] ?? defaultPrecision;
  }
  return undefined;
}

describe("WebGL renderer boundary", () => {
  it("Aurora carries the cloud fade across the sky and slopes without a precipitation pass", () => {
    const t = mount({ float: true });
    const r = t.renderer!;
    r.resize(1440, 930, 1);
    const home = { ...frame(), page: "home" as const };
    r.draw(home, .04, "clear");
    expect(t.uniforms.get("uCloudCover")).toBe(0);
    r.draw(home, .04, "clouds");
    const cover = t.uniforms.get("uCloudCover")!;
    expect(cover).toBeGreaterThan(0);
    expect(cover).toBeLessThan(1);
    expect(cover).toBe(t.uniforms.get("uCloud"));
    expect(t.uniforms.get("uCloudClock")).toBeGreaterThan(0);
    expect(t.voxelDraws.some(draw => draw.uniforms.has("uSnow"))).toBe(false);
    r.draw(home, .04, "clear");
    expect(t.uniforms.get("uCloudCover")).toBeLessThan(cover);
    r.dispose();
  });

  it("Aurora draws the weather with the current terrain and releases the pass on dispose", () => {
    const t = mount({ float: true });
    const r = t.renderer!;
    const home = { ...frame(), lat: 0 };
    const weather = () => t.voxelDraws.filter(draw => draw.uniforms.has("uSnow"));
    r.draw(home, .04, "clouds");
    expect(weather()).toHaveLength(0);
    r.draw(home, .04, "rain");
    expect(weather().at(-1)?.uniforms.get("uSnow")).toBe(0);
    expect(weather().at(-1)?.vertex).toContain("texelFetch(uField");
    r.draw(home, .04, "snow");
    expect(weather().at(-1)?.uniforms.get("uSnow")).toBe(1);
    const [rain, snow] = weather().slice(-2);
    expect(rain.uniforms.get("uSnow")).toBe(0);
    for (const pass of [rain, snow]) {
      for (const name of ["uFall", "uFrost"]) {
        expect(pass.uniforms.get(name)).toBeGreaterThan(0);
        expect(pass.uniforms.get(name)).toBeLessThan(1);
        expect(pass.uniforms.get(name)).toBe(t.uniforms.get(name));
      }
    }
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    t.voxelDraws.length = 0;
    r.draw(home, .04, "rain");
    expect(weather()).toHaveLength(0);
    r.dispose();
    expect(t.live.size).toBe(0);
  });

  it("Aurora draws the launch stage only while a cue is up, and lights the ground with it", () => {
    const t = mount({ float: true });
    const r = t.renderer!;
    const home = { ...frame(), lat: 0 };
    const gate: LaunchCue = { moment: "gate", cell: 24, delayMs: 0 };
    const staged = () => t.voxelDraws.filter(draw => draw.vertex === STAGE_VERTEX);
    r.draw(home, .04, "clear", null);
    expect(staged()).toHaveLength(0);
    expect(t.vectors.get("uStage")?.[3]).toBe(0);
    for (let step = 0; step < 60; step++) r.draw(home, .04, "clear", gate);
    expect(staged().at(-1)?.uniforms.get("uBuild")).toBeGreaterThan(1);
    expect(t.vectors.get("uStage")?.[3]).toBeGreaterThan(0);
    // A paused still and another page both clear the island at once.
    for (const [page, cue] of [["home", "off"], ["content", gate]] as const) {
      t.voxelDraws.length = 0;
      r.draw({ ...home, page }, .04, "clear", cue);
      expect(staged()).toHaveLength(0);
    }
    r.dispose();
    expect(t.live.size).toBe(0);
  });

  it("keeps the world when the driver refuses the launch stage", () => {
    const t = mount({ float: true });
    const r = t.renderer!;
    const home = { ...frame(), lat: 0 };
    r.draw(home, .04, "clear", null);
    t.failShader();
    expect(r.draw(home, .04, "clear", { moment: "return", cell: 24, delayMs: 0 }).submitted).toBe(true);
    expect(r.draw(home, .04, "clear", { moment: "return", cell: 24, delayMs: 0 }).submitted).toBe(true);
    expect(t.voxelDraws.some(draw => draw.vertex === STAGE_VERTEX)).toBe(false);
    expect(t.vectors.get("uStage")?.[3]).toBe(0);
    r.dispose();
    expect(t.live.size).toBe(0);
  });

  it("closes solid terrain skirts with nine cells while retaining the lattice three-cell depth", () => {
    const t = mount({ float: true }); const renderer = t.renderer!;
    try {
      renderer.draw({ ...frame(), lat: 0 }, .016);
      const solid = t.voxelDraws.at(-1)!;
      expect(voxelDepth(solid, 2, 1, 1)).toBe(9);
      expect(voxelDepth(solid, 2, .5, 1)).toBe(5.5);
      expect(voxelDepth(solid, 2, 0, 1)).toBe(2);
      renderer.draw({ ...frame(), lat: 1 }, .016);
      const lattice = t.voxelDraws.at(-1)!;
      expect(voxelDepth(lattice, 2, 1, 1)).toBe(3);
      expect(voxelDepth(lattice, 2, 1, .5)).toBe(2.125);
    } finally { renderer.dispose(); }
    expect(t.live.size).toBe(0);
  });
  it("uses a sub-unit island albedo floor without raising solid or non-island fragments", () => {
    const t = mount({ float: true }); const renderer = t.renderer!;
    try {
      renderer.draw(frame(), .016);
      const lattice = t.voxelDraws.at(-1)!;
      expect(voxelAlbedo(lattice, [.1, .2, .3], 1)).toEqual([.6, .588, .552]);
      expect(voxelAlbedo(lattice, [1.5, .9, .1], 1)).toEqual([1.5, .9, .552]);
      expect(voxelAlbedo(lattice, [.1, .1, .1], .5)).toEqual([.3, .294, .276]);
      expect(voxelAlbedo(lattice, [.1, .2, .3], 0)).toEqual([.1, .2, .3]);
      renderer.draw({ ...frame(), lat: 0 }, .016);
      expect(voxelAlbedo(t.voxelDraws.at(-1)!, [.1, .2, .3], 1)).toEqual([.1, .2, .3]);
    } finally { renderer.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("compresses exposed dark fragment highlights while preserving light-theme and low values", () => {
    const t = mount({ float: true }); const renderer = t.renderer!;
    try {
      renderer.draw(frame(), .016);
      const dark = t.voxelDraws.at(-1)!;
      expect(voxelExposedHighlight(dark, 2)).toBeCloseTo(.9714285714285714, 10);
      expect(voxelExposedHighlight(dark, 1)).toBeCloseTo(.9, 10);
      expect(voxelExposedHighlight(dark, .8)).toBe(.8);
      expect(voxelExposedHighlight(dark, .4, .5)).toBe(.2);
      // Exposure precedes the shoulder, including when exposure raises a dim input.
      expect(voxelExposedHighlight(dark, .5, 2)).toBeCloseTo(.9, 10);
      expect(voxelExposedHighlight(dark, 2, 1, .5)).toBeCloseTo(1.4857142857142858, 10);
      renderer.setPalette({ light: true, ink: [1, 1, 1], point: [.2, .2, .2], accent: [.5, .6, .7], haze: [1, 1, 1] });
      renderer.draw(frame(), .016);
      const light = t.voxelDraws.at(-1)!;
      expect(voxelExposedHighlight(light, 2)).toBe(2);
      expect(voxelExposedHighlight(light, .4, .5)).toBe(.2);
    } finally { renderer.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("limits island lighting compensation to the dark voxel theme without changing the existing field", () => {
    const t = mount({ float: true }); const renderer = t.renderer!;
    try {
      expect(renderer.draw(frame(), .016).submitted).toBe(true);
      const dark = t.voxelDraws.at(-1)!;
      expect(dark.uniforms.get("uLight")).toBe(0);
      renderer.setPalette({ light: true, ink: [1, 1, 1], point: [.2, .2, .2], accent: [.5, .6, .7], haze: [1, 1, 1] });
      expect(renderer.draw(frame(), .016).submitted).toBe(true);
      const light = t.voxelDraws.at(-1)!;
      expect(light.uniforms.get("uLight")).toBe(1);
      expect(voxelLighting(dark, .2, 1)).toBeCloseTo(1.25, 8);
      expect(voxelLighting(light, .2, 1)).toBeCloseTo(1.1, 8);
      // Direct shader probes cover the interpolation and island-weight edges.
      expect(voxelLighting(dark, .2, 1, .5)).toBeCloseTo(1.175, 8);
      expect(voxelLighting(dark, .2, .4)).toBeCloseTo(.5, 8);
      expect(voxelLighting(light, .2, .4)).toBeCloseTo(.44, 8);
      for (const draw of [dark, light]) {
        expect(voxelLighting(draw, 2, 1)).toBe(2);
        expect(voxelLighting(draw, .2, 0)).toBe(.2);
        expect(floatUniformPrecision(draw.vertex, "uLight", "highp")).toBe("highp");
        expect(floatUniformPrecision(draw.fragment, "uLight", "unspecified")).toBe("highp");
      }
      expect(renderer.draw({ ...frame(), lat: 0 }, .016).submitted).toBe(true);
      const solid = t.voxelDraws.at(-1)!;
      expect(solid.uniforms.get("uLat")).toBe(0);
      expect(voxelLighting(solid, .2, 1)).toBe(.2);
    } finally { renderer.dispose(); }
    expect(t.live.size).toBe(0);
  });
  it("passes interpolated page appearance through to points instead of switching from the page name", () => {
    const t = mount({ float: true });
    expect(t.renderer!.draw({ ...frame(), page: "content", home: .37, pointGain: .559 }, .016).submitted).toBe(true);
    expect(t.uniforms.get("uHome")).toBe(.37);
    expect(t.uniforms.get("uPointGain")).toBe(.559);
    t.renderer!.dispose(); expect(t.live.size).toBe(0);
  });
  it("reports the last submitted material across allocation changes and busy skips", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(r.draw(frame(), .016).submitted).toBe(true);
    expect(r.material).toBe("lattice");
    r.setTier({ ...fullTier, grid: 110, particleSide: 160 });
    expect(r.material).toBe("lattice");
    const passes = t.passes.length;
    t.wait("TIMEOUT_EXPIRED");
    expect(r.draw(frame(), .016).submitted).toBe(false);
    expect(r.material).toBe("lattice");
    expect(t.passes).toHaveLength(passes);
    t.wait("CONDITION_SATISFIED");
    expect(r.draw(frame(), .016).submitted).toBe(true);
    expect(r.material).toBe("lattice");
    expect(t.pointCounts).toEqual([65536, 25600]);
    t.wait("TIMEOUT_EXPIRED");
    expect(r.draw({ ...frame(), lat: 0 }, .016).submitted).toBe(false);
    expect(r.material).toBe("lattice");
    t.wait("ALREADY_SIGNALED");
    expect(r.draw({ ...frame(), lat: 0 }, .016).submitted).toBe(true);
    expect(r.material).toBe("solid");
    expect(t.pointCounts).toEqual([65536, 25600]);
    expect(t.instances).toEqual([25600, 12100, 12100]);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("polls final frame completion without submitting draws or changing textures", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(r.pollFrameComplete).toBeTypeOf("function");
    r.draw(frame(), .016);
    const passes = t.passes.length;
    const textures = vi.spyOn(t.gl, "texImage2D");
    t.wait("TIMEOUT_EXPIRED");
    expect(r.pollFrameComplete()).toBe(false);
    expect(r.pollFrameComplete()).toBe(false);
    expect(t.passes).toHaveLength(passes); expect(textures).not.toHaveBeenCalled();
    expect(t.fences).toHaveLength(1); expect(t.flushCount()).toBe(1);
    t.wait("CONDITION_SATISFIED");
    expect(r.pollFrameComplete()).toBe(true);
    expect([...t.live].filter(handle => handle.kind === "sync")).toHaveLength(0);
    const waits = t.waits.length;
    expect(r.pollFrameComplete()).toBe(true);
    expect(t.waits).toHaveLength(waits);
    expect(t.waits.every(wait => wait.flags === 0 && wait.timeout === 0)).toBe(true);
    r.dispose(); expect(r.pollFrameComplete()).toBe(false); expect(t.live.size).toBe(0);
  });

  it("fails closed when a completion-only fence poll fails", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(r.pollFrameComplete).toBeTypeOf("function");
    r.draw(frame(), .016); t.wait("WAIT_FAILED");
    expect(r.pollFrameComplete()).toBe(false);
    expect(t.callbacks.onLost).toHaveBeenCalledOnce();
    expect(r.material).toBe("solid"); expect(t.live.size).toBe(0);
  });
  it("skips all pass and texture work while one whole-frame fence is pending, then submits the latest state", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    const first = r.draw(frame(), .01);
    expect(first.submitted).toBe(true);
    expect(t.fences).toHaveLength(1);
    expect(t.fences[0].passes).toBe(t.passes.length);
    expect(t.flushCount()).toBe(1);
    const draws = t.passes.length;
    const textures = vi.spyOn(t.gl, "texImage2D");
    const binds = vi.spyOn(t.gl, "bindTexture");
    t.wait("TIMEOUT_EXPIRED");
    expect(r.draw({ ...frame(), profile: .4, simTime: 1 }, .02)).toMatchObject({ submitted: false, pointsSubmitted: false });
    expect(r.draw({ ...frame(), profile: .6, simTime: 2 }, .02)).toMatchObject({ submitted: false, pointsSubmitted: false });
    expect(t.passes).toHaveLength(draws);
    expect(textures).not.toHaveBeenCalled(); expect(binds).not.toHaveBeenCalled();
    expect(t.fences).toHaveLength(1);
    expect(t.waits.every(wait => wait.flags === 0 && wait.timeout === 0)).toBe(true);
    t.wait("CONDITION_SATISFIED");
    expect(r.draw({ ...frame(), profile: .9, simTime: 3 }, .02).submitted).toBe(true);
    expect(t.uniforms.get("uProfile")).toBe(.9);
    expect(t.uniforms.get("uTime")).toBe(3);
    expect(t.uniforms.get("uT")).toBeCloseTo(.06);
    expect(t.pointCounts).toEqual([65536, 65536]);
    expect([...t.live].filter(handle => handle.kind === "sync")).toHaveLength(1);
    expect(t.live.has(t.fences[0].handle)).toBe(false);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("bypasses backpressure for one-shot static palette and resize updates", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw(frame(), .016); t.wait("TIMEOUT_EXPIRED");
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    r.resize(1280, 720, 1);
    expect(r.draw({ ...frame(), exposure: .42 }, 0).submitted).toBe(true);
    r.setPalette({ light: true, ink: [1, 1, 1], point: [0, 0, 0], accent: [.5, .6, .7], haze: [1, 1, 1] });
    expect(r.draw(frame(), 0).submitted).toBe(true);
    expect(t.uniforms.get("uLight")).toBe(1);
    expect(t.waits).toHaveLength(0);
    expect([...t.live].filter(handle => handle.kind === "sync")).toHaveLength(1);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("never waits on an old fence after context loss and restoration", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw(frame(), .016);
    const old = t.fences[0]?.handle;
    expect(old).toBeDefined();
    t.canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    expect(t.live.has(old!)).toBe(false);
    expect(r.material).toBe("solid");
    t.canvas.dispatchEvent(new Event("webglcontextrestored"));
    expect(r.material).toBe("solid");
    expect(r.draw(frame(), .016).submitted).toBe(true);
    expect(t.waits).toHaveLength(0);
    expect(t.fences.at(-1)!.handle).not.toBe(old);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("falls back on a failed GPU fence wait and releases every resource", () => {
    const t = mount(); const r = t.renderer!;
    r.draw(frame(), .016); t.wait("WAIT_FAILED");
    expect(r.draw(frame(), .016)).toMatchObject({ submitted: false, pointsSubmitted: false });
    expect(t.callbacks.onLost).toHaveBeenCalledOnce();
    expect(t.live.size).toBe(0);
    r.dispose();
  });
  it("keeps the island at its world position while the content camera moves", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw(frame(), 0);
    const origin = t.vectors.get("uOrigin");
    const content = createWorldDirector({ phase: "idle", fraction: null, page: "content", scene: "horizon", material: "lattice" }).snap();
    r.draw(content, 0);
    expect(t.vectors.get("uOrigin")).toEqual(origin);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("projects the island seat's top centre for the character to stand on", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.resize(1440, 930, 1);
    const seat: [number, number] = [.2264, -.3591];
    r.setIslandSeat(seat);
    r.draw(frame(), 0);
    expect(r.islandTop).not.toBeNull();
    expect(r.islandTop!.x).toBeCloseTo((seat[0] * .5 + .5) * 1440, 6);
    expect(r.islandTop!.y).toBeCloseTo((.5 - seat[1] * .5) * 930, 6);
    // A seat change rebuilds the island around the new point, and the next draw
    // publishes that point instead of the old one.
    r.setIslandSeat([.1, -.3]);
    expect(r.islandTop).toBeNull();
    r.draw(frame(), 0);
    expect(r.islandTop!.x).toBeCloseTo((.1 * .5 + .5) * 1440, 6);
    expect(r.islandTop!.y).toBeCloseTo((.5 + .3 * .5) * 930, 6);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("sends flash and paper ink to rendering and suppresses flash in static policy", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw({ ...frame(), flash: 1.1, paperInk: .12 }, .016);
    expect(t.uniforms.get("uFlash")).toBe(1.1);
    expect(t.uniforms.get("uPaperInk")).toBe(.12);
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    r.draw({ ...frame(), flash: 1.1 }, 0);
    expect(t.uniforms.get("uFlash")).toBe(0);
    r.dispose(); expect(t.live.size).toBe(0);
  });
  it("acknowledges points only after their real draw pass completes", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(r.draw(frame(), .016).pointsSubmitted).toBe(true);
    expect(t.pointCounts).toEqual([65536]);
    const drawArrays = t.gl.drawArrays.bind(t.gl);
    vi.spyOn(t.gl, "drawArrays").mockImplementation((mode, first, count) => {
      if (mode === t.gl.POINTS) throw new Error("injected points draw failure");
      drawArrays(mode, first, count);
    });
    expect(r.draw(frame(), .016).pointsSubmitted).toBe(false);
    expect(t.callbacks.onLost).toHaveBeenCalledOnce();
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("does not acknowledge points in solid, epsilon, static, CSS, lost or disposed draws", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(r.draw({ ...frame(), lat: 0 }, .016).pointsSubmitted).toBe(false);
    expect(r.draw({ ...frame(), lat: .0001 }, .016).pointsSubmitted).toBe(false);
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    expect(r.draw(frame(), 0).pointsSubmitted).toBe(false);
    r.setTier({ kind: "css", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    expect(r.draw(frame(), 0).pointsSubmitted).toBe(false);
    t.canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    expect(r.draw(frame(), 0).pointsSubmitted).toBe(false);
    r.dispose(); expect(r.draw(frame(), 0).pointsSubmitted).toBe(false);
    expect(t.pointCounts).toEqual([]); expect(t.live.size).toBe(0);
  });

  it("does not acknowledge points when float allocation falls back to solid", () => {
    const unsupported = mount();
    expect(unsupported.renderer!.draw(frame(), .016).pointsSubmitted).toBe(false);
    unsupported.renderer!.dispose(); expect(unsupported.live.size).toBe(0);
    const t = mount({ float: true }); t.failLargeFloat();
    expect(t.renderer!.draw(frame(), .016).pointsSubmitted).toBe(false);
    expect(t.renderer!.capabilities.floatTargets).toBe(false);
    expect(t.pointCounts).toEqual([]);
    t.renderer!.dispose(); expect(t.live.size).toBe(0);
  });

  it("allocates lattice simulation lazily and renders the current particle budget", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(t.floatSizes.every(([width]) => width <= 2)).toBe(true);
    r.draw({ ...frame(), lat: 0 }, .016);
    expect(t.pointCounts).toEqual([]);
    expect(t.floatSizes.every(([width]) => width <= 2)).toBe(true);
    r.draw(frame(), .016);
    expect(r.material).toBe("lattice");
    expect(t.pointCounts).toEqual([65536]);
    expect(t.floatSizes.filter(([width]) => width === 256).length).toBeGreaterThanOrEqual(4);
    expect(t.passes.filter(pass => pass.mrt && pass.width === 256).length).toBeGreaterThanOrEqual(2);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("finishes the solid transition by releasing particles below the visible lattice boundary", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw({ ...frame(), lat: 0 }, .016);
    const baselineTextures = [...t.live].filter(handle => handle.kind === "texture").length;
    r.draw(frame(), .016);
    expect([...t.live].filter(handle => handle.kind === "texture")).toHaveLength(baselineTextures + 4);
    r.draw({ ...frame(), lat: .1 }, .016);
    expect(r.material).toBe("lattice");
    expect(t.uniforms.get("uLat")).toBe(.1);
    const pointsBefore = t.pointCounts.length, simulationsBefore = t.passes.filter(pass => pass.mrt).length;
    r.draw({ ...frame(), lat: .0001 }, .016);
    expect(r.material).toBe("solid");
    expect(t.pointCounts).toHaveLength(pointsBefore);
    expect(t.passes.filter(pass => pass.mrt)).toHaveLength(simulationsBefore);
    expect(t.uniforms.get("uLat")).toBe(0);
    expect(t.uniforms.get("uDots")).toBe(0);
    expect([...t.live].filter(handle => handle.kind === "texture")).toHaveLength(baselineTextures);
    expect(r.capabilities.floatTargets).toBe(true);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("sends uThaw, uBand, and light solid ambient/warm/cold palette uniforms", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.setPalette({
      light: true,
      ink: [.953, .945, .922],
      point: [.125, .137, .157],
      accent: [0, .47, .83],
      haze: [.953, .945, .922],
      ambient: [.92, .81, .78],
      warm: [.604, .443, .325],
      cold: [.376, .431, .608],
    });
    r.draw({ ...frame(), cry: 90, thaw: 24 }, .016);
    expect(t.uniforms.get("uThaw")).toBe(24);
    expect(t.uniforms.get("uBand")).toBeCloseTo(1.5, 6);
    expect(t.vectors.get("uAmbient")).toEqual([.92, .81, .78]);
    expect(t.vectors.get("uWarm")).toEqual([.604, .443, .325]);
    expect(t.vectors.get("uCold")).toEqual([.376, .431, .608]);
    expect(r.frontMax).toBeGreaterThan(120);
    expect(r.frontMax).toBeLessThan(260);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("allocates no word texture and never submits intro word uniforms", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw({ ...frame(), lat: 0 }, .016);
    const baselineTextures = [...t.live].filter(handle => handle.kind === "texture").length;
    r.draw(frame(), .016);
    expect([...t.live].filter(handle => handle.kind === "texture")).toHaveLength(baselineTextures + 4);
    expect(t.uniforms.get("uIntroActive") ?? 0).toBe(0);
    expect(t.uniforms.get("uWord")).toBeUndefined();
    expect(t.pointCounts).toEqual([65536]);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("snaps sky dots to an integer device-pixel pitch with a round one-pixel dot", () => {
    for (const dpr of [1, 1.25, 1.5]) {
      const t = mount(); const r = t.renderer!;
      r.resize(800, 600, dpr);
      r.draw(frame(), 0);
      expect(t.uniforms.get("uDotPitch")).toBe(Math.round(22 * dpr));
      expect(t.uniforms.get("uDotR")).toBe(Math.round(2 * dpr) * .5);
      expect(t.uniforms.get("uDotPx")).toBeUndefined();
      r.dispose(); expect(t.live.size).toBe(0);
    }
    const t = mount({ float: true }); const r = t.renderer!;
    r.resize(1440, 930, 1.5);
    r.draw(frame(), .016);
    const scale = t.canvas.width / 1440;
    expect(t.uniforms.get("uDotPitch")).toBe(Math.round(22 * scale));
    expect(t.uniforms.get("uCanvasH")).toBe(t.canvas.height);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("passes the measured page-header calm band to the sky in device pixels", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.resize(1440, 930, 1.5);
    r.setQuietBand({ x: 112, y: 106, width: 1216, height: 66 });
    r.draw(frame(), .016);
    const scaleX = t.canvas.width / 1440, scaleY = t.canvas.height / 930;
    expect(t.vectors.get("uQuietBand")).toEqual([112 * scaleX, 106 * scaleY, 1328 * scaleX, 172 * scaleY]);
    t.wait("CONDITION_SATISFIED");
    expect(r.pollFrameComplete()).toBe(true);
    r.setQuietBand(null);
    r.draw(frame(), .016);
    expect(t.vectors.get("uQuietBand")).toEqual([0, 0, 0, 0]);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("initializes a changed particle budget from the current terrain without a scatter burst", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.draw(frame(), .016);
    const count = t.live.size;
    r.setTier({ ...fullTier, grid: 110, particleSide: 160 });
    r.draw({ ...frame(), profile: 1 }, .016);
    expect(t.pointCounts.at(-1)).toBe(25600);
    const initialized = t.passes.filter(pass => pass.mrt && pass.width === 160 && pass.uniforms.get("uInitialize") === 1);
    expect(initialized.length).toBeGreaterThanOrEqual(1);
    expect(initialized[0].field).toBeDefined();
    expect(initialized[0].uniforms.get("uSpan")).toBe(160);
    expect(initialized[0].uniforms.get("uN")).toBe(110);
    expect(t.live.size).toBe(count);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("exposes hold melt and shock input while static tiers ignore interaction", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    expect(typeof r.press).toBe("function");
    expect(typeof r.release).toBe("function");
    expect(typeof r.shock).toBe("function");
    r.press([.5, -.6]);
    for (let index = 0; index < 30; index++) r.draw(frame(), .05);
    expect(r.melt).toBeGreaterThan(.6);
    expect(t.uniforms.get("uMeltP")).toBeGreaterThan(.6);
    r.release();
    for (let index = 0; index < 30; index++) r.draw(frame(), .05);
    expect(r.melt).toBeLessThan(.05);
    r.shock([0, -.5]); r.draw(frame(), .016);
    expect(t.uniforms.get("uShockT")).toBeGreaterThanOrEqual(0);
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    const pointCount = t.pointCounts.length;
    r.press([0, -.5]); r.shock([0, -.5]); r.draw(frame(), .05);
    expect(r.melt).toBe(0);
    expect(t.pointCounts).toHaveLength(pointCount);
    expect(r.material).toBe("solid");
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("keeps solid rendering alive when the real particle allocation fails", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    t.failLargeFloat(); r.draw(frame(), .016);
    expect(r.capabilities.floatTargets).toBe(false);
    expect(r.material).toBe("solid");
    expect(t.callbacks.onLost).not.toHaveBeenCalled();
    expect(t.instances.at(-1)).toBe(25600);
    expect(t.pointCounts).toEqual([]);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("uses normal alpha points and skips bloom on paper", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.setPalette({ ink: [1, 1, 1], point: [.1, .1, .1], accent: [.3, .6, .2], haze: [.95, .95, .95], light: true });
    r.draw(frame(), .016);
    expect(t.pointCounts).toEqual([65536]);
    // Straight-alpha ink over the transparent premultiplied sky must accumulate
    // coverage, not alpha squared, or the paper shows through the ridge.
    expect(t.blends.at(-1)).toEqual([t.gl.SRC_ALPHA, t.gl.ONE_MINUS_SRC_ALPHA, t.gl.ONE, t.gl.ONE_MINUS_SRC_ALPHA]);
    expect(t.uniforms.get("uAmt")).toBe(0);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("preserves animated solid terrain pointer feedback without allocating particles", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    r.setPointer([.5, -.6]); r.draw({ ...frame(), lat: 0 }, .05);
    expect(t.uniforms.get("uPtrOn")).toBeGreaterThan(0);
    expect(t.pointCounts).toEqual([]);
    expect(t.floatSizes.every(([width]) => width <= 2)).toBe(true);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("returns null when WebGL2 creation is unavailable or throws", () => {
    const canvas = document.createElement("canvas");
    const getContext = vi.spyOn(canvas, "getContext").mockReturnValue(null);
    expect(createWorldRenderer(canvas, { onLost() {}, onRestored() {} })).toBeNull();
    getContext.mockImplementation(() => { throw new Error("disabled GPU"); });
    expect(createWorldRenderer(canvas, { onLost() {}, onRestored() {} })).toBeNull();
  });

  it("owns every GL resource and disposes once, including its context listeners", () => {
    const t = mount({ float: true });
    expect(t.renderer).not.toBeNull();
    expect(t.renderer!.material).toBe("solid");
    t.renderer!.resize(1280, 720, 1.5);
    t.renderer!.draw(frame(), 0);
    t.renderer!.dispose(); t.renderer!.dispose();
    expect(t.live.size).toBe(0);
    t.canvas.dispatchEvent(new Event("webglcontextrestored"));
    expect(t.callbacks.onRestored).not.toHaveBeenCalled();
    expect(t.live.size).toBe(0);
  });

  it("replaces resize and downgrade targets without retaining the old allocations", () => {
    const t = mount(); const r = t.renderer!;
    r.resize(800, 600, 1.5);
    r.draw(frame(), 0); // Compare submitted states, each owning exactly one frame fence.
    const count = t.live.size;
    for (let i = 0; i < 5; i++) {
      r.resize(900 + i, 620 + i, 1.5);
      r.draw(frame(), 0);
    }
    expect(t.live.size).toBe(count);
    r.setTier({ ...fullTier, grid: 110, dprCap: 1, particleSide: 160 });
    r.draw(frame(), 0);
    expect(t.instances.at(-1)).toBe(12100);
    expect(t.uniforms.get("uSpan")).toBe(160);
    expect(t.textures.some(size => size[0] === 110 && size[1] === 110)).toBe(true);
    expect(t.live.size).toBe(count);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("checks the actual float MRT framebuffer rather than assuming the extension works", () => {
    const valid = mount({ float: true });
    expect(valid.renderer!.capabilities.floatTargets).toBe(true);
    valid.renderer!.dispose();
    const invalid = mount({ float: true, floatComplete: false });
    expect(invalid.renderer!.capabilities.floatTargets).toBe(false);
    expect(invalid.renderer!.material).toBe("solid");
    invalid.renderer!.draw(frame(), 0);
    expect(invalid.instances.at(-1)).toBe(25600);
    invalid.renderer!.dispose(); expect(invalid.live.size).toBe(0);
  });

  it("draws static tiers with zero delta without allocating a float simulation or scheduling frames", () => {
    const raf = vi.fn(); vi.stubGlobal("requestAnimationFrame", raf);
    const t = mount({ float: true }); const r = t.renderer!;
    r.setTier({ kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true });
    const result = r.draw(frame(), 0);
    expect(t.instances).toEqual([12100]);
    expect(t.uniforms.get("uLat")).toBe(0);
    expect(result.cpuMs).toBeGreaterThanOrEqual(0);
    expect(result.gpuMs).toBeNull();
    expect(raf).not.toHaveBeenCalled();
    expect(t.floatSizes.every(([width]) => width <= 2)).toBe(true);
    r.dispose(); vi.unstubAllGlobals();
  });

  it("rebuilds once after context loss and stays failed after a second loss", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    const lost = new Event("webglcontextlost", { cancelable: true });
    t.canvas.dispatchEvent(lost);
    expect(lost.defaultPrevented).toBe(true);
    r.draw(frame(), .016); expect(t.instances).toHaveLength(0);
    t.canvas.dispatchEvent(new Event("webglcontextrestored"));
    expect(t.callbacks.onRestored).toHaveBeenCalledTimes(1);
    r.draw(frame(), 0); expect(t.instances).toHaveLength(1);
    expect(t.pointCounts).toEqual([65536]);
    t.canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    t.canvas.dispatchEvent(new Event("webglcontextrestored"));
    r.draw(frame(), 0); expect(t.instances).toHaveLength(1);
    expect(t.callbacks.onLost).toHaveBeenCalledTimes(2);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("cleans partial shader compilation failure and failed target replacement", () => {
    const bad = glBoundary(); bad.failShader();
    const canvas = document.createElement("canvas");
    vi.spyOn(canvas, "getContext").mockReturnValue(bad.gl);
    expect(createWorldRenderer(canvas, { onLost() {}, onRestored() {} })).toBeNull();
    expect(bad.live.size).toBe(0);
    const t = mount(); t.failFramebuffer();
    expect(() => t.renderer!.resize(600, 400, 1)).not.toThrow();
    expect(t.callbacks.onLost).toHaveBeenCalledTimes(1);
    t.renderer!.dispose(); expect(t.live.size).toBe(0);
  });

  it("releases a vertex shader when fragment compilation fails without detaching an unattached shader", () => {
    const bad = glBoundary({ shaderFailureAt: 2 });
    const canvas = document.createElement("canvas");
    vi.spyOn(canvas, "getContext").mockReturnValue(bad.gl);
    expect(createWorldRenderer(canvas, { onLost() {}, onRestored() {} })).toBeNull();
    expect(bad.live.size).toBe(0);
    expect(bad.errors).toEqual([]);
  });

  it("reports asynchronous GPU cost separately from CPU cost and deletes completed queries", () => {
    const t = mount({ timer: true }); const r = t.renderer!;
    expect(r.draw(frame(), .016).gpuMs).toBeNull();
    expect(r.draw(frame(), .016).gpuMs).toBe(2.5);
    expect([...t.live].filter(handle => handle.kind === "query")).toHaveLength(1);
    r.dispose(); expect(t.live.size).toBe(0);
  });

  it("caps oversized full-screen surfaces to the pixel budget and allocates bloom only when dark bloom is active", () => {
    const t = mount(); const r = t.renderer!;
    r.resize(3840, 2160, 1.5);
    expect(t.canvas.width * t.canvas.height).toBeLessThanOrEqual(2560 * 1440 + 4096);
    expect(t.canvas.width).toBeGreaterThan(2000);
    // Light theme does not use bloom, so no bloom FBOs stay allocated.
    r.setPalette({ light: true, ink: [1, 1, 1], point: [.2, .2, .2], accent: [.5, .6, .7], haze: [1, 1, 1] });
    r.draw(frame(), 0);
    const lightFbos = [...t.live].filter(handle => handle.kind === "framebuffer").length;
    // Dark theme allocates the two bloom targets on demand.
    r.setPalette({ light: false, ink: [0, 0, 0], point: [1, 1, 1], accent: [.5, .9, .5], haze: [.2, .2, .2] });
    r.draw({ ...frame(), bloom: 0.4 }, 0);
    const darkFbos = [...t.live].filter(handle => handle.kind === "framebuffer").length;
    expect(darkFbos).toBe(lightFbos + 2);
    // Returning to light theme releases those bloom targets immediately.
    r.setPalette({ light: true, ink: [1, 1, 1], point: [.2, .2, .2], accent: [.5, .6, .7], haze: [1, 1, 1] });
    r.draw(frame(), 0);
    expect([...t.live].filter(handle => handle.kind === "framebuffer").length).toBe(lightFbos);
    r.dispose(true);
    expect(t.live.size).toBe(0);
    expect([t.canvas.width, t.canvas.height]).toEqual([0, 0]);
  });

  it("disables pointer picking and clears hover heat on content pages and restores it on home", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.setPointer([.2, -.4]);
      r.draw(frame(), .05);
      expect(t.uniforms.get("uPtrOn")).toBeGreaterThan(0);
      expect(t.uniforms.get("uDecay")).toBeGreaterThan(0);
      expect(t.vectors.get("uPtr")![0]).toBeLessThan(9999);

      // On content pages, pointer picking stops and residual terrain heat is wiped immediately.
      r.draw({ ...frame(), page: "content" }, .05);
      expect(t.uniforms.get("uPtrOn")).toBe(0);
      expect(t.uniforms.get("uDecay")).toBe(0);
      expect(t.vectors.get("uPtr")).toEqual([99999, 99999]);

      // Returning to home re-enables hover picking when pointer moves again.
      r.setPointer([.2, -.4]);
      r.draw(frame(), .05);
      expect(t.uniforms.get("uPtrOn")).toBeGreaterThan(0);
      expect(t.uniforms.get("uDecay")).toBeGreaterThan(0);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("bypasses an animated GPU fence when the live palette changes so stale themes never flash", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      expect(r.draw(frame(), .016).submitted).toBe(true);
      t.wait("TIMEOUT_EXPIRED");
      expect(r.draw(frame(), .016).submitted).toBe(false);
      r.setPalette({ light: true, ink: [1, 1, 1], point: [.1, .1, .1], accent: [.4, .5, .6], haze: [1, 1, 1] });
      expect(r.draw(frame(), 0).submitted).toBe(true);
      expect(t.uniforms.get("uLight")).toBe(1);
      // Subsequent normal animated frames still honor the fence.
      expect(r.draw(frame(), .016).submitted).toBe(false);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("consumes launch shock on non-home pages when lattice is active while keeping hover hold and melt disabled", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      const contentFrame = createWorldDirector({
        phase: "preparing", fraction: 0, page: "content", scene: "horizon", material: "lattice",
      }).snap();
      r.press([.5, -.6]);
      r.shock([0, -.5]);
      r.draw({ ...contentFrame, simTime: 4.25 }, .05);

      // Launch shock is consumed and forwarded to particle simulation on content pages.
      expect(t.uniforms.get("uShockT")).toBe(4.25);
      expect(t.vectors.get("uShockAt")![0]).toBeLessThan(9999);
      // Hover highlight, decay, and press melt remain disabled off Home.
      expect(r.melt).toBe(0);
      expect(t.uniforms.get("uMeltP")).toBe(0);
      expect(t.uniforms.get("uPtrOn")).toBe(0);
      expect(t.uniforms.get("uDecay")).toBe(0);
      expect(t.vectors.get("uPtr")).toEqual([99999, 99999]);

      // Subsequent content frames preserve the in-flight shock timestamp while still ignoring hold/melt.
      for (let index = 0; index < 10; index++) r.draw({ ...contentFrame, simTime: 4.25 + (index + 1) * .05 }, .05);
      expect(t.uniforms.get("uShockT")).toBe(4.25);
      expect(r.melt).toBe(0);
      expect(t.uniforms.get("uMeltP")).toBe(0);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("ramps pointer hover strength up and fades it out over the same 120 ms", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.setPointer([.2, -.4]);
      r.draw(frame(), .03); r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(.5, 5);
      r.draw(frame(), .03); r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(1, 5);
      r.setPointer(null);
      r.draw(frame(), .03); r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(.5, 5);
      r.draw(frame(), .03); r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBe(0);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("keeps the hover target until the strength has faded over the same 120 ms ramp", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.setPointer([.2, -.4]);
      for (let index = 0; index < 4; index++) r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(1, 5);
      const target = t.vectors.get("uPtr");
      expect(target![0]).toBeLessThan(9999);
      r.setPointer(null);
      r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(.75, 5);
      expect(t.vectors.get("uPtr")).toEqual(target);
      r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(.5, 5);
      expect(t.vectors.get("uPtr")).toEqual(target);
      r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBeCloseTo(.25, 5);
      expect(t.vectors.get("uPtr")).toEqual(target);
      r.draw(frame(), .03);
      expect(t.uniforms.get("uPtrOn")).toBe(0);
      expect(t.vectors.get("uPtr")).toEqual([99999, 99999]);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("widens the crystal growth edge through uEdge while keeping the ring band narrow", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.draw(frame(), .016);
      expect(t.uniforms.get("uEdge")).toBeCloseTo(1.5, 6);
      const growing = { ...frame(), front: 40, cry: 40, frontMax: 130, ringAmp: 1 };
      for (let index = 0; index < 120; index++) r.draw(growing, .016);
      expect(t.uniforms.get("uEdge")).toBeGreaterThan(4);
      expect(t.uniforms.get("uBand")).toBeCloseTo(1.5, 6);
      const settled = { ...frame(), front: 130, cry: 130, frontMax: 130, ringAmp: 0, thaw: 0 };
      for (let index = 0; index < 240; index++) r.draw(settled, .016);
      expect(t.uniforms.get("uEdge")).toBeCloseTo(1.5, 2);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("keeps the launch ring on the rising crystal surface while the growth edge is wide", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.draw(frame(), .016);
      const growing = { ...frame(), front: 40, cry: 40, frontMax: 130, ring: 40, ringAmp: 1, charge: 1 };
      for (let index = 0; index < 120; index++) r.draw(growing, .016);
      const edge = t.uniforms.get("uEdge")!;
      const ring = t.uniforms.get("uFront")!;
      expect(edge).toBeGreaterThan(4);
      expect(ring).toBeLessThan(40 - 2);
      expect(ring).toBeGreaterThan(40 - 8);
      const thawing = { ...growing, front: 0, cry: 40, thaw: 20, ring: 20, ringAmp: 1 };
      r.draw(thawing, .016);
      expect(t.uniforms.get("uFront")).toBeCloseTo(20, 6);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("keeps the instance and point counts during launch growth and scene blends", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      const launch = { ...frame(), front: 30, cry: 30, frontMax: 128, ringAmp: 1 };
      for (let index = 0; index < 60; index++) {
        r.draw({ ...launch, front: 30 + index, cry: 30 + index, ringAmp: Math.max(0, 1 - index / 30) }, .016);
      }
      const afterLaunch = t.instances.at(-1);
      expect(new Set(t.instances)).toEqual(new Set([afterLaunch]));
      expect(new Set(t.pointCounts)).toEqual(new Set([65536]));
      const content = createWorldDirector({ phase: "idle", fraction: null, page: "content", scene: "massif", material: "lattice" }).snap();
      for (let index = 0; index <= 20; index++) r.draw({ ...content, profile: index / 20 }, .016);
      expect(new Set(t.instances)).toEqual(new Set([afterLaunch]));
      expect(new Set(t.pointCounts)).toEqual(new Set([65536]));
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("acquires a transparent premultiplied WebGL2 context", () => {
    const boundary = glBoundary();
    const canvas = document.createElement("canvas");
    const getContext = vi.spyOn(canvas, "getContext").mockReturnValue(boundary.gl);
    const renderer = createWorldRenderer(canvas, { onLost() {}, onRestored() {} });
    expect(renderer).not.toBeNull();
    expect(getContext).toHaveBeenCalledWith("webgl2", expect.objectContaining({ alpha: true, premultipliedAlpha: true }));
    renderer!.dispose();
    expect(boundary.live.size).toBe(0);
  });

  it("blends same-theme palette accents over 0.24 s in animated mode and snaps on static tier or zero dt", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    try {
      r.setPalette({ light: false, ink: [0, 0, 0], point: [1, 1, 1], accent: [0, 0, 0], haze: [.2, .2, .2] });
      r.draw(frame(), .016);
      expect(t.vectors.get("uAccent")).toEqual([0, 0, 0]);

      r.setPalette({ light: false, ink: [0, 0, 0], point: [1, 1, 1], accent: [1, .5, 0], haze: [.2, .2, .2] });
      r.draw(frame(), .04);
      r.draw(frame(), .04);
      r.draw(frame(), .04);
      const mid = t.vectors.get("uAccent")!;
      expect(mid[0]).toBeCloseTo(.5, 5);
      expect(mid[1]).toBeCloseTo(.25, 5);
      expect(mid[2]).toBeCloseTo(0, 5);

      r.draw(frame(), .04);
      r.draw(frame(), .04);
      r.draw(frame(), .04);
      const done = t.vectors.get("uAccent")!;
      expect(done[0]).toBeCloseTo(1, 5);
      expect(done[1]).toBeCloseTo(.5, 5);

      // Zero dt snaps immediately to the target palette.
      r.setPalette({ light: false, ink: [0, 0, 0], point: [1, 1, 1], accent: [.2, .4, .8], haze: [.2, .2, .2] });
      r.draw(frame(), 0);
      expect(t.vectors.get("uAccent")![0]).toBeCloseTo(.2, 5);

      // Static tier snaps immediately even with positive dt.
      r.setTier({ ...fullTier, kind: "static" });
      r.setPalette({ light: false, ink: [0, 0, 0], point: [1, 1, 1], accent: [.9, .1, .3], haze: [.2, .2, .2] });
      r.draw(frame(), .016);
      expect(t.vectors.get("uAccent")![0]).toBeCloseTo(.9, 5);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it.each([110, 160] as const)("Aurora limits the %i grid to turning rows and mirrors the sweep", grid => {
    const flip = { family: "forge", direction: 1, elapsedMs: TERRAIN_FLIP_MS / 2 } as const;
    const band = terrainFlipBand(flip, grid);
    const [first, start, lag, direction] = band.uniform;
    const rows = band.count / grid;
    expect(first).toBeGreaterThan(0);
    expect(first + rows).toBeLessThan(grid);
    expect(start + lag).toBeGreaterThan(1);
    expect(start).toBeLessThanOrEqual(1);
    expect(start - (rows - 1) * lag).toBeGreaterThanOrEqual(0);
    expect(start - rows * lag).toBeLessThan(0);
    expect(terrainFlipBand({ ...flip, direction: -1 }, grid)).toEqual({
      count: band.count, uniform: [first, start, lag, -direction],
    });
  });

  it.each(["lattice", "solid"] as const)("Aurora draws closed %s top cells only during the flip on the same mesh", material => {
    const t = mount({ float: material === "lattice" }); const r = t.renderer!;
    const draw = vi.spyOn(t.gl, "drawArraysInstanced");
    const director = createWorldDirector({ phase: "idle", fraction: null, page: "home", scene: "massif", material });
    const idle = director.step(0, 0);
    const terrainFlip = { family: "fabric", direction: -1, elapsedMs: TERRAIN_FLIP_MS / 2 } as const;
    try {
      r.draw(idle, .016);
      const seat = r.islandTop;
      const origin = t.vectors.get("uOrigin");
      const textures = t.textures.length;
      r.draw({ ...idle, terrainFlip }, .016);
      expect(draw).toHaveBeenCalledTimes(3);
      expect(draw).toHaveBeenLastCalledWith(t.gl.TRIANGLES, 0, 36, terrainFlipBand(terrainFlip, 160).count);
      expect(t.vectors.get("uFlip")).toEqual([0, 0, 0, 0]);
      expect(t.vectors.get("uOrigin")).toEqual(origin);
      expect(r.islandTop).toEqual(seat);
      expect(t.textures).toHaveLength(textures);
      expect(t.voxelDraws.at(-1)!.vertex).toContain("max(20., uIsland + 10.)");
      expect(t.voxelDraws.at(-1)!.vertex).toContain("vN.xy = roll * aNor.xy");
      expect(t.voxelDraws.at(-1)!.fragment).toContain("mix(mix(uCold, uWarm, vTurn.y), uAccent");
      r.draw(idle, .016);
      expect(draw).toHaveBeenCalledTimes(4);
      expect(draw).toHaveBeenLastCalledWith(t.gl.TRIANGLES, 0, 30, 160 * 160);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });

  it("allocates the 32x32 glyph texture lazily and uploads once per glyph id via texSubImage2D", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    const subImage = vi.spyOn(t.gl, "texSubImage2D");
    try {
      r.draw(frame(), .016);
      const idleTextures = [...t.live].filter(handle => handle.kind === "texture").length;
      expect(subImage).not.toHaveBeenCalled();

      const director = createWorldDirector({ phase: "idle", fraction: null, page: "home", scene: "horizon", material: "lattice" });
      director.triggerGlyph("fabric", 0);
      const glyphFrame1 = director.step(.4, 400);
      r.draw(glyphFrame1, .016);
      expect([...t.live].filter(handle => handle.kind === "texture")).toHaveLength(idleTextures + 1);
      expect(subImage).toHaveBeenCalledTimes(1);
      expect(subImage.mock.calls[0]?.slice(4, 7)).toEqual([32, 32, t.gl.RGBA]);
      expect(t.uniforms.get("uGlyphActive")).toBe(1);
      expect(t.uniforms.get("uGlyphPull")).toBeGreaterThan(0);

      // Subsequent frames of the same glyph id reuse the uploaded texture without another upload.
      const glyphFrame2 = director.step(.2, 600);
      r.draw(glyphFrame2, .016);
      expect(subImage).toHaveBeenCalledTimes(1);
    } finally { r.dispose(); }
    expect(t.live.size).toBe(0);
  });
});

describe("crystals behind a reading page", () => {
  it("keeps a launch's crystals down behind a reading page and grows them back on Home", () => {
    const t = mount({ float: true }); const r = t.renderer!;
    const director = createWorldDirector({ phase: "running", fraction: null, page: "content", station: "library", scene: "horizon", material: "lattice" });
    let now = 0, current = director.step(0, now);
    const run = (seconds: number) => {
      for (let index = 0; index < Math.round(seconds * 60); index++) { now += 1000 / 60; current = director.step(1 / 60, now); }
    };
    const drawnCrystal = () => { r.draw(current, .016); return t.voxelDraws.at(-1)!.uniforms.get("uCry")!; };
    try {
      run(3);
      expect(current.cry).toBeGreaterThan(100);
      expect(drawnCrystal()).toBeLessThan(.5);
      director.setInputs({ phase: "running", fraction: null, page: "home", scene: "horizon", material: "lattice" });
      run(.1);
      const regrowing = drawnCrystal();
      expect(regrowing).toBeGreaterThan(.5);
      expect(regrowing).toBeLessThan(current.cry - 1);
      run(3);
      expect(drawnCrystal()).toBeGreaterThan(current.cry * .99);
    } finally { r.dispose(); }
  });
});

describe("visible ring radius", () => {
  it("keeps a cancelled launch's fading ring on the growing surface until it is gone", () => {
    const edge = 12, band = 2;
    const growing = visibleRingRadius({ ring: 114.8, thaw: 0 }, edge, band);
    expect(growing).toBeCloseTo(109.8, 6);
    // The thaw has begun at the island while the frontier's ring fades out where it was.
    expect(visibleRingRadius({ ring: 114.8, thaw: 9 }, edge, band)).toBeCloseTo(growing, 6);
    // Once it rides the thaw edge it is drawn on the thaw's full surface.
    expect(visibleRingRadius({ ring: 9, thaw: 9 }, edge, band)).toBe(9);
  });
});
