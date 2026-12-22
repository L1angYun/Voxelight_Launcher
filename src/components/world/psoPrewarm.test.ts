// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  PSO_PREWARM_MAX_DEFERRALS,
  PSO_PREWARM_MIN_IDLE_MS,
  schedulePsoPrewarm,
  type PsoPrewarmDeadline,
  type PsoPrewarmResult,
} from "./psoPrewarm";
import { createWorldRenderer } from "./renderer";
import { createWorldDirector } from "./worldDirector";
import type { Tier } from "./qualityTier";
import { POINT_VERTEX, SIMULATION_FRAGMENT } from "./shaders";
import { STAGE_VERTEX } from "./launchStage";

const staticTier: Tier = { kind: "static", grid: 110, particleSide: 0, dprCap: 1, forceSolid: true };
const roomy: PsoPrewarmDeadline = { didTimeout: false, timeRemaining: () => 8 };

function idleQueue() {
  const queue: Array<(deadline: PsoPrewarmDeadline) => void> = [];
  const requestIdleCallback = vi.fn((
    callback: (deadline: PsoPrewarmDeadline) => void,
    _options?: { timeout?: number },
  ) => {
    queue.push(callback);
    return queue.length;
  });
  const cancelIdleCallback = vi.fn((_handle: number) => undefined);
  return {
    timers: { requestIdleCallback, cancelIdleCallback },
    queue,
    flush(deadline: PsoPrewarmDeadline = roomy) { queue.shift()?.(deadline); },
  };
}

describe("shader prewarm scheduler", () => {
  it("runs at most three idle slices and asks for idle again between them", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "continue") };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers });

    expect(idle.timers.requestIdleCallback).toHaveBeenCalledTimes(1);
    expect(idle.timers.requestIdleCallback.mock.calls[0][1]).toEqual({ timeout: 500 });
    expect(host.prewarmSlice).not.toHaveBeenCalled();
    idle.flush();
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(0);
    idle.flush();
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(1);
    idle.flush();
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(2);
    expect(host.prewarmSlice).toHaveBeenCalledTimes(3);
    expect(idle.queue).toHaveLength(0);
    cancel();
  });

  it("waits for a roomier idle period instead of running in a short one", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "continue") };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers });
    const short: PsoPrewarmDeadline = { didTimeout: false, timeRemaining: () => PSO_PREWARM_MIN_IDLE_MS - .5 };

    idle.flush(short);
    expect(host.prewarmSlice).not.toHaveBeenCalled();
    expect(idle.queue).toHaveLength(1);
    idle.flush();
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(0);

    // A timed-out callback runs even with no time left: the browser never
    // went idle within the 500 ms the scheduler promised to wait.
    idle.flush({ didTimeout: true, timeRemaining: () => 0 });
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(1);
    idle.flush();
    expect(host.prewarmSlice).toHaveBeenLastCalledWith(2);
    expect(host.prewarmSlice).toHaveBeenCalledTimes(3);
    expect(idle.queue).toHaveLength(0);
    cancel();
  });

  it("caps the deferrals so a constantly busy frame loop cannot starve the sequence", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "done") };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers });
    const short: PsoPrewarmDeadline = { didTimeout: false, timeRemaining: () => 0 };

    for (let index = 0; index < PSO_PREWARM_MAX_DEFERRALS; index++) idle.flush(short);
    expect(host.prewarmSlice).not.toHaveBeenCalled();
    idle.flush(short);
    expect(host.prewarmSlice).toHaveBeenCalledTimes(1);
    expect(idle.timers.requestIdleCallback).toHaveBeenCalledTimes(PSO_PREWARM_MAX_DEFERRALS + 1);
    expect(idle.queue).toHaveLength(0);
    cancel();
  });

  it("stops immediately when the renderer reports unavailable or done", () => {
    for (const result of ["unavailable", "done"] as const) {
      const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => result) };
      const idle = idleQueue();
      const cancel = schedulePsoPrewarm(host, { timers: idle.timers });
      idle.flush();
      expect(host.prewarmSlice).toHaveBeenCalledTimes(1);
      expect(idle.queue).toHaveLength(0);
      cancel();
    }
  });

  it("treats a throwing slice as finished instead of breaking the renderer", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => { throw new Error("driver rejection"); }) };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers });
    expect(() => idle.flush()).not.toThrow();
    expect(host.prewarmSlice).toHaveBeenCalledTimes(1);
    expect(idle.queue).toHaveLength(0);
    cancel();
  });

  it("cancels a pending callback and releases the in-flight lock", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "continue") };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers });
    cancel();
    expect(idle.timers.cancelIdleCallback).toHaveBeenCalledTimes(1);
    idle.flush();
    expect(host.prewarmSlice).not.toHaveBeenCalled();

    // A later schedule is a new sequence rather than the cancelled one.
    const again = schedulePsoPrewarm(host, { timers: idle.timers });
    expect(again).not.toBe(cancel);
    expect(idle.timers.requestIdleCallback).toHaveBeenCalledTimes(2);
    again();
  });

  it("returns the same cancel handle while a sequence is in flight", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "continue") };
    const idle = idleQueue();
    const first = schedulePsoPrewarm(host, { timers: idle.timers });
    const second = schedulePsoPrewarm(host, { timers: idle.timers });
    expect(second).toBe(first);
    expect(idle.timers.requestIdleCallback).toHaveBeenCalledTimes(1);
    first();
  });

  it("falls back to a macrotask when requestIdleCallback is unavailable", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "done") };
    let pending: (() => void) | null = null;
    const cancel = schedulePsoPrewarm(host, {
      timers: {
        setTimeout: callback => { pending = callback; return 1; },
        clearTimeout: () => { pending = null; },
      },
    });
    expect(host.prewarmSlice).not.toHaveBeenCalled();
    const run = pending as (() => void) | null;
    expect(run).not.toBeNull();
    run!();
    expect(host.prewarmSlice).toHaveBeenCalledTimes(1);
    cancel();
  });

  it("uses requestIdleCallback's timeout option rather than a busy wait", () => {
    const host = { prewarmSlice: vi.fn((): PsoPrewarmResult => "done") };
    const idle = idleQueue();
    const cancel = schedulePsoPrewarm(host, { timers: idle.timers, timeoutMs: 250 });
    expect(idle.timers.requestIdleCallback.mock.calls[0][1]).toEqual({ timeout: 250 });
    cancel();
  });
});

// ---------------------------------------------------------------------------
// Renderer boundary: the prewarm only links the lazy particle pair and the
// launch stage on the existing context. It never draws, never allocates a target and makes no GL
// call at all once every program is linked.
// ---------------------------------------------------------------------------

type Handle = { kind: string; id: number };

function glBoundary(options: { float?: boolean; failFragment?: string } = {}) {
  let sequence = 0, enumSequence = 1;
  const constants = new Map<string, number>();
  const live = new Set<Handle>();
  const calls: string[] = [];
  const textureSizes = new Map<Handle, number[]>();
  const shaderTypes = new Map<Handle, number>(), shaderSources = new Map<Handle, string>();
  const attached = new Map<Handle, Set<Handle>>();
  const linked = new Map<Handle, { vertex: string; fragment: string }>();
  let draws = 0;
  let currentProgram: Handle | null = null;
  let boundTexture: Handle | null = null;

  const create = (kind: string) => {
    const handle = { kind, id: ++sequence };
    live.add(handle);
    return handle;
  };
  const remove = (handle: Handle | null) => {
    if (!handle) return;
    if (!live.delete(handle)) throw new Error(`double delete of ${handle.kind}`);
  };
  const constant = (name: string) => {
    if (!constants.has(name)) constants.set(name, enumSequence++);
    return constants.get(name)!;
  };
  const noOp = () => undefined;
  const methods: Record<string, unknown> = {
    createShader: (type: number) => { const shader = create("shader"); shaderTypes.set(shader, type); return shader; },
    deleteShader: remove,
    shaderSource: (shader: Handle, source: string) => { shaderSources.set(shader, source); },
    compileShader: noOp,
    getShaderParameter: () => true,
    createProgram: () => create("program"),
    deleteProgram: remove,
    attachShader: (program: Handle, shader: Handle) => {
      if (!attached.has(program)) attached.set(program, new Set());
      attached.get(program)!.add(shader);
    },
    detachShader: (program: Handle, shader: Handle) => { attached.get(program)?.delete(shader); },
    linkProgram: (program: Handle) => {
      const sources = { vertex: "", fragment: "" };
      for (const shader of attached.get(program) ?? []) {
        if (shaderTypes.get(shader) === constant("VERTEX_SHADER")) sources.vertex = shaderSources.get(shader) ?? "";
        if (shaderTypes.get(shader) === constant("FRAGMENT_SHADER")) sources.fragment = shaderSources.get(shader) ?? "";
      }
      linked.set(program, sources);
    },
    getProgramParameter: (program: Handle) => !options.failFragment || linked.get(program)?.fragment !== options.failFragment,
    getShaderInfoLog: () => "",
    getProgramInfoLog: () => "injected program link failure",
    getUniformLocation: (program: Handle, name: string) => ({ program, name }),
    useProgram: (program: Handle | null) => { currentProgram = program; },
    uniform1f: (location: { program: Handle; name: string }) => { expect(currentProgram).toBe(location.program); },
    uniform1i: noOp,
    uniform2f: noOp,
    uniform3fv: noOp,
    uniform4f: noOp,
    uniformMatrix4fv: noOp,
    createTexture: () => create("texture"),
    deleteTexture: remove,
    bindTexture: (_target: number, texture: Handle) => { boundTexture = texture; },
    texImage2D: (_target: number, _level: number, _internal: number, width: number, height: number) => {
      if (boundTexture) textureSizes.set(boundTexture, [width, height]);
    },
    texParameteri: noOp,
    activeTexture: noOp,
    createFramebuffer: () => create("framebuffer"),
    deleteFramebuffer: remove,
    bindFramebuffer: noOp,
    framebufferTexture2D: noOp,
    drawBuffers: noOp,
    checkFramebufferStatus: () => constant("FRAMEBUFFER_COMPLETE"),
    getError: () => constant("NO_ERROR"),
    createRenderbuffer: () => create("renderbuffer"),
    deleteRenderbuffer: remove,
    bindRenderbuffer: noOp,
    renderbufferStorageMultisample: noOp,
    renderbufferStorage: noOp,
    framebufferRenderbuffer: noOp,
    createBuffer: () => create("buffer"),
    deleteBuffer: remove,
    bindBuffer: noOp,
    bufferData: noOp,
    createVertexArray: () => create("vao"),
    deleteVertexArray: remove,
    bindVertexArray: noOp,
    enableVertexAttribArray: noOp,
    vertexAttribPointer: noOp,
    vertexAttribDivisor: noOp,
    getParameter: (name: number) => name === constant("MAX_TEXTURE_SIZE") || name === constant("MAX_RENDERBUFFER_SIZE") ? 4096
      : name === constant("MAX_SAMPLES") ? 4 : 0,
    getExtension: (name: string) => name === "EXT_color_buffer_float" && options.float ? {} : null,
    getInternalformatParameter: () => new Int32Array([4, 2, 1]),
    viewport: noOp,
    clearColor: noOp,
    clear: noOp,
    enable: noOp,
    disable: noOp,
    depthMask: noOp,
    cullFace: noOp,
    frontFace: noOp,
    drawArrays: () => { draws++; },
    drawArraysInstanced: () => { draws++; },
    fenceSync: () => create("sync"),
    clientWaitSync: (sync: Handle) => { expect(live.has(sync)).toBe(true); return constant("ALREADY_SIGNALED"); },
    deleteSync: remove,
    flush: noOp,
    blendFunc: noOp,
    blendFuncSeparate: noOp,
    blitFramebuffer: noOp,
    isContextLost: () => false,
  };
  const gl = new Proxy(methods, {
    get: (target, name: string) => {
      if (/^[A-Z][A-Z_0-9]+$/.test(name)) return constant(name);
      const value = target[name];
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => { calls.push(name); return (value as (...values: unknown[]) => unknown)(...args); };
    },
  }) as unknown as WebGL2RenderingContext;
  const programs = (match: (source: { vertex: string; fragment: string }) => boolean) =>
    [...linked.entries()].filter(([handle, source]) => live.has(handle) && match(source)).length;
  return {
    gl, live, calls, linked,
    draws: () => draws,
    simulationPrograms: () => programs(source => source.fragment === SIMULATION_FRAGMENT),
    pointPrograms: () => programs(source => source.vertex === POINT_VERTEX),
    stagePrograms: () => programs(source => source.vertex === STAGE_VERTEX),
    oneByOneTextures: () => [...live].filter(handle => {
      const size = textureSizes.get(handle);
      return handle.kind === "texture" && size?.[0] === 1 && size?.[1] === 1;
    }).length,
  };
}

function mount(options: Parameters<typeof glBoundary>[0] = {}) {
  const boundary = glBoundary(options);
  const canvas = document.createElement("canvas");
  const getContext = vi.spyOn(canvas, "getContext").mockReturnValue(boundary.gl);
  const renderer = createWorldRenderer(canvas, { onLost() {}, onRestored() {} })!;
  const frame = createWorldDirector({ phase: "idle", fraction: null, page: "home", scene: "horizon", material: "lattice" }).step(0, 0);
  return { ...boundary, canvas, getContext, renderer, frame };
}

afterEach(() => vi.restoreAllMocks());

describe("renderer shader prewarm", () => {
  it("is a no-op without any GL call once a lattice Home has linked every program", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;
    expect(renderer.draw({ ...t.frame, lat: 1 }, .016).submitted).toBe(true);
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    expect(renderer.prewarmSlice(0)).toBe("done");
    expect(t.stagePrograms()).toBe(1);

    const calls = t.calls.length, draws = t.draws(), links = t.linked.size, live = t.live.size;
    const oneByOne = t.oneByOneTextures();
    expect(renderer.prewarmSlice(0)).toBe("done");
    expect(renderer.prewarmSlice(1)).toBe("done");
    expect(t.calls.length).toBe(calls);
    expect(t.draws()).toBe(draws);
    expect(t.linked.size).toBe(links);
    expect(t.live.size).toBe(live);
    expect(t.oneByOneTextures()).toBe(oneByOne);

    renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("links the particle pair one program per slice on a solid Home, and the first lattice frame reuses it", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;
    expect(renderer.draw({ ...t.frame, lat: 0 }, .016).submitted).toBe(true);
    expect(t.simulationPrograms()).toBe(0);
    expect(t.pointPrograms()).toBe(0);
    const draws = t.draws(), oneByOne = t.oneByOneTextures();

    expect(renderer.prewarmSlice(0)).toBe("continue");
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(0);
    // Repeating a completed slice is a no-op, which protects StrictMode.
    expect(renderer.prewarmSlice(0)).toBe("continue");
    expect(t.simulationPrograms()).toBe(1);

    expect(renderer.prewarmSlice(1)).toBe("continue");
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    expect(t.stagePrograms()).toBe(0);
    expect(renderer.prewarmSlice(2)).toBe("done");
    expect(t.stagePrograms()).toBe(1);
    // Linking only: no dummy draw and no transient 1x1 target.
    expect(t.draws()).toBe(draws);
    expect(t.oneByOneTextures()).toBe(oneByOne);
    // One context for the renderer's lifetime; the prewarm reused it.
    expect(t.getContext).toHaveBeenCalledTimes(1);

    // A Settings toggle to lattice now draws without linking anything.
    const links = t.linked.size;
    expect(renderer.draw({ ...t.frame, lat: 1 }, .016).pointsSubmitted).toBe(true);
    expect(t.linked.size).toBe(links);

    renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("finishes a half-done pair when a lattice frame arrives between the two slices", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;
    expect(renderer.draw({ ...t.frame, lat: 0 }, .016).submitted).toBe(true);
    expect(renderer.prewarmSlice(0)).toBe("continue");
    expect(renderer.draw({ ...t.frame, lat: 1 }, .016).pointsSubmitted).toBe(true);
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    expect(renderer.prewarmSlice(1)).toBe("done");
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("reuses the particle program pair across solid transitions instead of relinking", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;

    // First lattice frame links the pair lazily.
    expect(renderer.draw({ ...t.frame, lat: 1 }, .016).submitted).toBe(true);
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    const links = t.linked.size;
    // A solid frame (a Settings material toggle) releases only the simulation targets...
    expect(renderer.draw({ ...t.frame, lat: 0 }, .016).submitted).toBe(true);
    // ...so returning to lattice reuses the already-linked programs.
    expect(renderer.draw({ ...t.frame, lat: 1 }, .016).submitted).toBe(true);
    expect(t.linked.size).toBe(links);
    expect(t.simulationPrograms()).toBe(1);
    expect(t.pointPrograms()).toBe(1);
    renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("links only the launch stage when the tier cannot show the lattice", () => {
    const t = mount({ float: false });
    expect(t.renderer.prewarmSlice(0)).toBe("done");
    expect(t.stagePrograms()).toBe(1);
    const calls = t.calls.length;
    expect(t.renderer.prewarmSlice(1)).toBe("done");
    expect(t.calls.length).toBe(calls);
    expect(t.simulationPrograms()).toBe(0);
    t.renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("is unavailable on the static tier without touching GL", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;
    renderer.setTier(staticTier);
    const calls = t.calls.length;
    expect(renderer.prewarmSlice(0)).toBe("unavailable");
    expect(renderer.prewarmSlice(1)).toBe("unavailable");
    expect(t.calls.length).toBe(calls);
    expect(t.simulationPrograms()).toBe(0);
    renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("is unavailable after context loss and after dispose", () => {
    const t = mount({ float: true });
    const renderer = t.renderer;
    t.canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    expect(renderer.prewarmSlice(0)).toBe("unavailable");
    expect(t.simulationPrograms()).toBe(0);
    renderer.dispose();
    expect(renderer.prewarmSlice(0)).toBe("unavailable");
    expect(t.live.size).toBe(0);
  });

  it("releases a half-linked pair on context loss", () => {
    const t = mount({ float: true });
    expect(t.renderer.prewarmSlice(0)).toBe("continue");
    expect(t.simulationPrograms()).toBe(1);
    t.canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    expect(t.simulationPrograms()).toBe(0);
    t.renderer.dispose();
    expect(t.live.size).toBe(0);
  });

  it("does not create a WebGL context when WebGL2 is unavailable", () => {
    const canvas = document.createElement("canvas");
    const getContext = vi.spyOn(canvas, "getContext").mockReturnValue(null);
    expect(createWorldRenderer(canvas, { onLost() {}, onRestored() {} })).toBeNull();
    expect(getContext).toHaveBeenCalledTimes(1);
  });

  it("stops on a failed link and leaves nothing behind", () => {
    const t = mount({ float: true, failFragment: SIMULATION_FRAGMENT });
    const live = t.live.size;
    expect(t.renderer.prewarmSlice(0)).toBe("done");
    expect(t.live.size).toBe(live);
    expect(t.simulationPrograms()).toBe(0);
    // The next lattice frame reports the failure as before and falls back to solid.
    expect(t.renderer.draw({ ...t.frame, lat: 1 }, .016).submitted).toBe(true);
    expect(t.renderer.capabilities.floatTargets).toBe(false);
    expect(t.renderer.material).toBe("solid");
    t.renderer.dispose();
    expect(t.live.size).toBe(0);
  });
});
