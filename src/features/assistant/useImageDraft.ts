// SPDX-License-Identifier: GPL-3.0-only
import { useCallback, useEffect, useRef, useState, type ClipboardEvent } from "react";

export const MAX_IMAGES = 4;
export const MAX_IMAGE_BYTES = 512 * 1024;
const MAX_SOURCE_BYTES = 20 * 1024 * 1024;
const MAX_EDGE = 1568;
const MAX_PIXELS = 64_000_000;
const allowed = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);

export interface DraftImage {
  id: number;
  url: string;
}

type Issue = "format" | "size" | "count" | "read";

function readDataUrl(blob: Blob) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = reject;
    reader.readAsDataURL(blob);
  });
}

// Check the encoded dimensions before asking the browser for a pixel buffer.
// JPEG can have metadata before its frame header. Refuse an unknown size
// rather than reading an unbounded chain of segments or decoding on trust.
async function sourcePixels(file: File): Promise<number> {
  const bytes = await new Promise<ArrayBuffer>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as ArrayBuffer);
    reader.onerror = reject;
    reader.readAsArrayBuffer(file.slice(0, 1024 * 1024));
  });
  const data = new DataView(bytes);
  const tag = (start: number, length: number) => String.fromCharCode(...new Uint8Array(bytes, start, length));
  if (tag(0, 8) === "\x89PNG\r\n\x1a\n" && tag(12, 4) === "IHDR") {
    return data.getUint32(16) * data.getUint32(20);
  }
  if (tag(0, 6) === "GIF87a" || tag(0, 6) === "GIF89a") {
    return data.getUint16(6, true) * data.getUint16(8, true);
  }
  if (tag(0, 4) === "RIFF" && tag(8, 4) === "WEBP") {
    switch (tag(12, 4)) {
      case "VP8X": {
        const size = (at: number) => 1 + data.getUint16(at, true) + (data.getUint8(at + 2) << 16);
        return size(24) * size(27);
      }
      case "VP8L": {
        if (data.getUint8(20) !== 0x2f) return 0;
        const bits = data.getUint32(21, true);
        return (1 + (bits & 0x3fff)) * (1 + ((bits >>> 14) & 0x3fff));
      }
      case "VP8 ":
        if (tag(23, 3) !== "\x9d\x01\x2a") return 0;
        return (data.getUint16(26, true) & 0x3fff) * (data.getUint16(28, true) & 0x3fff);
    }
  }
  if (data.getUint16(0) === 0xffd8) {
    let i = 2;
    while (i < bytes.byteLength && data.getUint8(i++) === 0xff) {
      while (data.getUint8(i) === 0xff) i++;
      const marker = data.getUint8(i++);
      if (marker === 0xda || marker === 0xd9) break;
      const length = data.getUint16(i);
      if (length < 2 || i + length > bytes.byteLength) break;
      if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
        return length >= 8 ? data.getUint16(i + 3) * data.getUint16(i + 5) : 0;
      }
      i += length;
    }
  }
  return 0;
}

// The provider sees only a canvas still, never the original bytes, name or path.
async function prepare(file: File): Promise<{ url: string } | { issue: Issue }> {
  if (!allowed.has(file.type) && (file.type || !/\.(png|jpe?g|webp|gif)$/i.test(file.name))) {
    return { issue: "format" };
  }
  if (file.size > MAX_SOURCE_BYTES) return { issue: "size" };
  try {
    const pixels = await sourcePixels(file);
    if (!pixels) return { issue: "read" };
    if (pixels > MAX_PIXELS) return { issue: "size" };
    const bitmap = await createImageBitmap(file);
    try {
      if (bitmap.width * bitmap.height > MAX_PIXELS) return { issue: "size" };
      const canvas = document.createElement("canvas");
      const context = canvas.getContext("2d");
      if (!context) return { issue: "read" };
      const scale = Math.min(1, MAX_EDGE / Math.max(bitmap.width, bitmap.height));
      for (const [factor, quality] of [[1, .9], [1, .78], [.75, .75], [.5, .72]]) {
        canvas.width = Math.max(1, Math.round(bitmap.width * scale * factor));
        canvas.height = Math.max(1, Math.round(bitmap.height * scale * factor));
        // Give transparent pixels a stable background in the opaque output.
        context.fillStyle = "white";
        context.fillRect(0, 0, canvas.width, canvas.height);
        context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        const blob = await new Promise<Blob | null>(resolve => canvas.toBlob(resolve, "image/jpeg", quality));
        if (!blob || blob.type !== "image/jpeg") return { issue: "read" };
        if (blob.size <= MAX_IMAGE_BYTES) return { url: await readDataUrl(blob) };
      }
      return { issue: "size" };
    } finally {
      bitmap.close();
    }
  } catch {
    return { issue: "read" };
  }
}

export function useImageDraft() {
  const [images, setImages] = useState<DraftImage[]>([]);
  const [issue, setIssue] = useState<Issue>();
  const [preparing, setPreparing] = useState(false);
  useEffect(() => {
    if (!issue) return;
    const timer = window.setTimeout(() => setIssue(undefined), 6000);
    return () => window.clearTimeout(timer);
  }, [issue]);
  const next = useRef(0);
  const queue = useRef(Promise.resolve());
  const pending = useRef(0);
  const reserved = useRef(0);
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, []);

  const reset = useCallback(() => {
    generation.current++;
    pending.current = 0;
    reserved.current = 0;
    setImages([]);
    setPreparing(false);
    setIssue(undefined);
  }, []);

  // An Auto retry owns the submitted batch only. New pastes may already be
  // queued or complete, so never invalidate the draft's generation here.
  const restore = useCallback((submitted: DraftImage[]) => {
    reserved.current += submitted.length;
    setImages(current => [...submitted, ...current]);
  }, []);

  function paste(event: ClipboardEvent<HTMLTextAreaElement>, setText: (text: string) => void) {
    const data = event.clipboardData;
    if (!data) return;
    const files = Array.from(data.files ?? []);
    if (!files.length) {
      for (const item of Array.from(data.items ?? [])) {
        const file = item.kind === "file" && item.getAsFile();
        if (file) files.push(file);
      }
    }
    if (!files.length) return;
    event.preventDefault();
    const text = data.getData("text/plain");
    if (text) {
      const field = event.currentTarget;
      field.setRangeText(text, field.selectionStart, field.selectionEnd, "end");
      setText(field.value);
    }

    const room = MAX_IMAGES - reserved.current;
    setIssue(files.length > room ? "count" : undefined);
    if (room <= 0) return;
    const batch = generation.current;
    setPreparing(true);
    // Serialize decodes even across rapid pastes. A clear or a closed tab
    // invalidates unfinished work before it can reach a different draft.
    for (const file of files.slice(0, room)) {
      reserved.current++;
      pending.current++;
      queue.current = queue.current.then(async () => {
        if (generation.current !== batch) return;
        const result = await prepare(file);
        if (generation.current !== batch) return;
        if ("issue" in result) {
          reserved.current--;
          setIssue(result.issue);
        } else {
          const image = { id: ++next.current, url: result.url };
          setImages(current => [...current, image]);
        }
        pending.current--;
        if (pending.current === 0) setPreparing(false);
      });
    }
  }

  function remove(id: number) {
    reserved.current--;
    setIssue(undefined);
    setImages(current => current.filter(image => image.id !== id));
  }
  const overLimit = images.length > MAX_IMAGES;
  return { images, preparing, issue: overLimit ? "count" : issue, overLimit, paste, remove, reset, restore };
}
