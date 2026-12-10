import { createCurvatureMap, type CurvatureGeometry } from "./geometry";

export const MAX_CURVATURE_CACHE_BYTES = 4 * 1024 * 1024;
const images = new Map<string, { value: string; bytes: number }>();
const asyncImages = new Map<string, { url: string; bytes: number; decoded: boolean }>();
const inFlightRequests = new Map<string, Array<(url: string | null) => void>>();
const capacity = 32;
let cachedBytes = 0;
let asyncCachedBytes = 0;

let workerInstance: Worker | null = null;
let workerFailed = false;
let workerRequestId = 0;
const workerCallbacks = new Map<number, (blob: Blob | null) => void>();

function imageBytes(value: string): number {
  return value.length * 2;
}

export function clearCurvatureMapCache() {
  images.clear();
  cachedBytes = 0;
  for (const entry of asyncImages.values()) {
    if (typeof URL.revokeObjectURL === "function") {
      try {
        URL.revokeObjectURL(entry.url);
      } catch {
        // Ignore mock URL errors.
      }
    }
  }
  asyncImages.clear();
  asyncCachedBytes = 0;
  inFlightRequests.clear();
  if (workerInstance) {
    workerInstance.terminate();
    workerInstance = null;
  }
  workerFailed = false;
  workerCallbacks.clear();
}

export function curvatureMapCacheBytes(): number {
  return cachedBytes;
}

export function curvatureMapKey(shape: CurvatureGeometry): string {
  const pose = shape.optics;
  return [
    shape.width,
    shape.height,
    shape.radius,
    shape.bevel ?? 20,
    shape.inset ?? 0,
    shape.refraction ?? 0.9,
    shape.dispersion ?? 1.15,
    shape.singlePass ? 1 : 0,
    pose?.bendX ?? 0,
    pose?.bendY ?? 0,
    pose?.pressure ?? 0,
    pose?.stretch ?? 0,
    pose?.heading ?? 0,
  ].join("|");
}

function encodePngSync(shape: CurvatureGeometry): string | null {
  try {
    const map = createCurvatureMap(shape);
    const canvas = document.createElement("canvas");
    canvas.width = map.width;
    canvas.height = map.height;
    const context = canvas.getContext("2d");
    if (!context) return null;
    const pixels = context.createImageData(map.width, map.height);
    pixels.data.set(map.data);
    context.putImageData(pixels, 0, 0);
    return canvas.toDataURL("image/png");
  } catch {
    return null;
  }
}

/** Bounded reuse across remounts; a live pose is part of the numeric field. */
export function curvatureMapImage(shape: CurvatureGeometry): string | null {
  const key = curvatureMapKey(shape);
  const cached = images.get(key);
  if (cached !== undefined) {
    images.delete(key);
    images.set(key, cached);
    return cached.value;
  }
  const image = encodePngSync(shape);
  if (!image) return null;
  const bytes = imageBytes(image);
  if (bytes <= MAX_CURVATURE_CACHE_BYTES) {
    images.set(key, { value: image, bytes });
    cachedBytes += bytes;
    while (images.size > capacity || cachedBytes > MAX_CURVATURE_CACHE_BYTES) {
      const oldestKey = images.keys().next().value;
      if (oldestKey === undefined || oldestKey === key) break;
      const oldest = images.get(oldestKey);
      images.delete(oldestKey);
      if (oldest) cachedBytes = Math.max(0, cachedBytes - oldest.bytes);
    }
  }
  return image;
}

export function decodeImageUrl(url: string): Promise<void> {
  if (typeof Image === "undefined" || typeof Image.prototype?.decode !== "function") {
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    try {
      const img = new Image();
      img.decoding = "async";
      img.src = url;
      void img.decode().then(
        () => resolve(),
        () => resolve(),
      );
    } catch {
      resolve();
    }
  });
}

function getOrCreateWorker(): Worker | null {
  if (workerFailed || typeof Worker === "undefined" || typeof OffscreenCanvas === "undefined") {
    return null;
  }
  if (workerInstance) return workerInstance;
  try {
    const worker = new Worker(new URL("./curvatureWorker.ts", import.meta.url), { type: "module" });
    worker.addEventListener("message", (event: MessageEvent<{ id: number; blob?: Blob }>) => {
      const callback = workerCallbacks.get(event.data.id);
      if (!callback) return;
      workerCallbacks.delete(event.data.id);
      callback(event.data.blob ?? null);
    });
    worker.addEventListener("error", () => {
      workerFailed = true;
      for (const callback of workerCallbacks.values()) callback(null);
      workerCallbacks.clear();
      worker.terminate();
      if (workerInstance === worker) workerInstance = null;
    });
    workerInstance = worker;
    return worker;
  } catch {
    workerFailed = true;
    return null;
  }
}

function encodeMapBlobMainThread(shape: CurvatureGeometry, onBlob: (blob: Blob | null) => void): void {
  try {
    const map = createCurvatureMap(shape);
    const fill = (context: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D) => {
      const pixels = context.createImageData(map.width, map.height);
      pixels.data.set(map.data);
      context.putImageData(pixels, 0, 0);
    };
    const fallback = () => {
      try {
        const canvas = document.createElement("canvas");
        if (typeof canvas.toBlob !== "function") {
          onBlob(null);
          return;
        }
        canvas.width = map.width;
        canvas.height = map.height;
        const context = canvas.getContext("2d", { willReadFrequently: true });
        if (!context) {
          onBlob(null);
          return;
        }
        fill(context);
        canvas.toBlob(onBlob, "image/png");
      } catch {
        onBlob(null);
      }
    };
    if (typeof OffscreenCanvas !== "undefined") {
      try {
        const canvas = new OffscreenCanvas(map.width, map.height);
        const context = canvas.getContext("2d", { willReadFrequently: true });
        if (context && typeof canvas.convertToBlob === "function") {
          fill(context);
          void canvas.convertToBlob({ type: "image/png" }).then(onBlob, fallback);
          return;
        }
      } catch {
        // Fallback to DOM canvas below.
      }
    }
    fallback();
  } catch {
    onBlob(null);
  }
}

function encodeMapBlobAsync(shape: CurvatureGeometry, onBlob: (blob: Blob | null) => void): void {
  const worker = getOrCreateWorker();
  if (worker) {
    const id = ++workerRequestId;
    workerCallbacks.set(id, (blob) => {
      if (blob) {
        onBlob(blob);
      } else {
        encodeMapBlobMainThread(shape, onBlob);
      }
    });
    try {
      worker.postMessage({ id, shape });
      return;
    } catch {
      workerCallbacks.delete(id);
      workerFailed = true;
    }
  }
  encodeMapBlobMainThread(shape, onBlob);
}

function trimAsyncCache(protectedKey?: string): void {
  for (const [key, entry] of asyncImages) {
    if (asyncImages.size <= capacity && asyncCachedBytes <= MAX_CURVATURE_CACHE_BYTES) break;
    if (key === protectedKey) continue;
    asyncImages.delete(key);
    asyncCachedBytes = Math.max(0, asyncCachedBytes - entry.bytes);
    if (typeof URL.revokeObjectURL === "function") {
      try {
        URL.revokeObjectURL(entry.url);
      } catch {
        // Ignore mock URL errors.
      }
    }
  }
}

export function getCachedAsyncCurvatureMap(shape: CurvatureGeometry): string | null {
  const key = curvatureMapKey(shape);
  const hit = asyncImages.get(key);
  if (!hit) return null;
  asyncImages.delete(key);
  asyncImages.set(key, hit);
  return hit.url;
}

/**
 * Generate a curvature map asynchronously (in a Web Worker when available),
 * decode it off the paint thread via img.decode(), and deliver the Blob URL.
 */
export function requestCurvatureMap(
  shape: CurvatureGeometry,
  onReady: (url: string | null, shape: CurvatureGeometry) => void,
): () => void {
  let cancelled = false;
  const key = curvatureMapKey(shape);
  const hit = asyncImages.get(key);
  if (hit) {
    asyncImages.delete(key);
    asyncImages.set(key, hit);
    if (hit.decoded) {
      onReady(hit.url, shape);
      return () => {
        cancelled = true;
      };
    }
    void decodeImageUrl(hit.url).then(() => {
      hit.decoded = true;
      if (!cancelled) onReady(hit.url, shape);
    });
    return () => {
      cancelled = true;
    };
  }

  const deliver = (url: string | null) => {
    if (!cancelled) onReady(url, shape);
  };

  const existing = inFlightRequests.get(key);
  if (existing) {
    existing.push(deliver);
    return () => {
      cancelled = true;
    };
  }

  const waiters = [deliver];
  inFlightRequests.set(key, waiters);
  const clonedShape: CurvatureGeometry = {
    ...shape,
    optics: shape.optics ? { ...shape.optics } : undefined,
  };

  const finishAll = (url: string | null) => {
    inFlightRequests.delete(key);
    for (const waiter of waiters) waiter(url);
  };

  if (typeof URL.createObjectURL !== "function") {
    const dataUrl = curvatureMapImage(clonedShape);
    if (!dataUrl) {
      finishAll(null);
    } else {
      void decodeImageUrl(dataUrl).then(() => finishAll(dataUrl));
    }
    return () => {
      cancelled = true;
    };
  }

  encodeMapBlobAsync(clonedShape, (blob) => {
    if (!blob) {
      const dataUrl = curvatureMapImage(clonedShape);
      if (!dataUrl) {
        finishAll(null);
      } else {
        void decodeImageUrl(dataUrl).then(() => finishAll(dataUrl));
      }
      return;
    }
    let url: string | null = null;
    try {
      url = URL.createObjectURL(blob);
    } catch {
      url = null;
    }
    if (!url) {
      finishAll(null);
      return;
    }
    const entry = { url, bytes: Math.max(0, blob.size), decoded: false };
    asyncImages.set(key, entry);
    asyncCachedBytes += entry.bytes;
    trimAsyncCache(key);
    void decodeImageUrl(url).then(() => {
      entry.decoded = true;
      finishAll(url);
    });
  });

  return () => {
    cancelled = true;
  };
}

/**
 * Prewarm a curvature map during idle time (requestIdleCallback) before a menu opens.
 */
export function prewarmGlassMap(
  shape:
    | CurvatureGeometry
    | {
        width: number;
        height: number;
        radius?: number;
        bevel?: number;
        inset?: number;
        refraction?: number;
        dispersion?: number;
        singlePass?: boolean;
      },
): () => void {
  const fullShape: CurvatureGeometry = {
    width: shape.width,
    height: shape.height,
    radius: shape.radius ?? 20,
    bevel: shape.bevel ?? 28,
    inset: shape.inset ?? 0,
    refraction: shape.refraction ?? 0.9,
    dispersion: shape.dispersion ?? 0,
    singlePass: shape.singlePass ?? true,
  };
  let cancelled = false;
  let cancelRequest: (() => void) | null = null;
  const run = () => {
    if (cancelled) return;
    cancelRequest = requestCurvatureMap(fullShape, () => {});
  };
  const globalIdle = globalThis as typeof globalThis & {
    requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number;
    cancelIdleCallback?: (id: number) => void;
  };
  if (typeof globalIdle.requestIdleCallback === "function") {
    const handle = globalIdle.requestIdleCallback(run, { timeout: 500 });
    return () => {
      cancelled = true;
      globalIdle.cancelIdleCallback?.(handle);
      cancelRequest?.();
    };
  }
  const timer = setTimeout(run, 0);
  return () => {
    cancelled = true;
    clearTimeout(timer);
    cancelRequest?.();
  };
}

/** A surface owns one asynchronous encoder, one waiting pose and bounded URLs. */
export function createLiveCurvatureMaps(onImage: (source: string, shape: CurvatureGeometry) => void) {
  type Request = { key: string; shape: CurvatureGeometry };
  const cache = new Map<string, { url: string; bytes: number }>();
  let cacheBytes = 0;
  let desired: Request | null = null;
  let encoding: Request | null = null;
  let published: string | null = null;
  let disposed = false;

  const trim = () => {
    for (const [key, entry] of cache) {
      if (cache.size <= capacity && cacheBytes <= MAX_CURVATURE_CACHE_BYTES) break;
      if (key === published) continue;
      cache.delete(key);
      cacheBytes = Math.max(0, cacheBytes - entry.bytes);
      URL.revokeObjectURL(entry.url);
    }
  };
  const publish = (request: Request, source: string) => {
    if (disposed || request.key === published) return;
    const emit = () => {
      if (disposed || desired?.key !== request.key || request.key === published) return;
      published = request.key;
      onImage(source, request.shape);
    };
    if (typeof Image !== "undefined" && typeof Image.prototype?.decode === "function") {
      void decodeImageUrl(source).then(emit);
    } else {
      emit();
    }
  };
  const start = () => {
    if (disposed || encoding || !desired) return;
    const request = desired;
    const hit = cache.get(request.key);
    if (hit !== undefined) {
      cache.delete(request.key);
      cache.set(request.key, hit);
      publish(request, hit.url);
      return;
    }
    encoding = request;
    const complete = (blob: Blob | null) => {
      if (disposed) return;
      encoding = null;
      if (blob) {
        let source: string | null = null;
        try {
          source = URL.createObjectURL(blob);
        } catch {
          // Retain the last valid image.
        }
        if (source) {
          const bytes = Math.max(0, blob.size);
          cache.set(request.key, { url: source, bytes });
          cacheBytes += bytes;
          if (desired?.key === request.key) publish(desired, source);
          trim();
        }
      }
      if (desired?.key !== request.key) start();
    };
    try {
      if (typeof URL.createObjectURL !== "function") {
        encoding = null;
        return;
      }
      encodeMapBlobMainThread(request.shape, complete);
    } catch {
      encoding = null;
    }
  };
  return {
    update(shape: CurvatureGeometry) {
      if (disposed) return;
      desired = {
        key: curvatureMapKey(shape),
        shape: { ...shape, optics: shape.optics && { ...shape.optics } },
      };
      const hit = cache.get(desired.key);
      if (hit !== undefined) {
        cache.delete(desired.key);
        cache.set(desired.key, hit);
        publish(desired, hit.url);
      } else {
        start();
      }
    },
    dispose() {
      disposed = true;
      desired = null;
      for (const entry of cache.values()) URL.revokeObjectURL(entry.url);
      cache.clear();
      cacheBytes = 0;
    },
  };
}
