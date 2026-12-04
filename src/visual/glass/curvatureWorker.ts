/// <reference lib="webworker" />
import { createCurvatureMap, type CurvatureGeometry } from "./geometry";

interface CurvatureWorkerRequest {
  id: number;
  shape: CurvatureGeometry;
}

self.addEventListener("message", (event: MessageEvent<CurvatureWorkerRequest>) => {
  const { id, shape } = event.data;
  try {
    const map = createCurvatureMap(shape);
    if (typeof OffscreenCanvas === "undefined") {
      self.postMessage({ id, error: "OffscreenCanvas unavailable" });
      return;
    }
    const canvas = new OffscreenCanvas(map.width, map.height);
    const context = canvas.getContext("2d");
    if (!context) {
      self.postMessage({ id, error: "2D context unavailable" });
      return;
    }
    const pixels = context.createImageData(map.width, map.height);
    pixels.data.set(map.data);
    context.putImageData(pixels, 0, 0);
    void canvas.convertToBlob({ type: "image/png" }).then(
      (blob) => self.postMessage({ id, blob }),
      (error) => self.postMessage({ id, error: String(error) }),
    );
  } catch (error) {
    self.postMessage({ id, error: String(error) });
  }
});
