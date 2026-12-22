// SPDX-License-Identifier: GPL-3.0-only
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { MOTION } from "../../design/motion";

interface GlideBox {
  left: number;
  top: number;
  width: number;
  height: number;
}
interface GlideElement {
  el: HTMLElement;
  box: GlideBox;
}
interface GlideLayout {
  surface: GlideElement;
  header: GlideElement;
  headerLeft: GlideElement[];
  headerRight: GlideElement[];
  top: GlideElement[];
  transcript: GlideElement;
  jump: GlideElement | null;
  bottom: GlideElement[];
  transcriptRadius: string;
  surfaceRadius: string;
  transcriptScrollTop: number;
  transcriptScrollHeight: number;
  transcriptClientHeight: number;
  items: GlideElement[];
}
interface GlideLayer {
  el: HTMLElement;
  normal: Keyframe;
  max: Keyframe;
  frames?: { maximize: Keyframe[]; restore: Keyframe[] };
}
const glideBox = (element: HTMLElement): GlideBox => {
  const rect = element.getBoundingClientRect();
  return { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
};

/** Everything whose place differs between Lumen's 800x640 sheet and the window-sized one. */
function readGlideLayout(dialog: HTMLDialogElement): GlideLayout | null {
  const one = (selector: string) => dialog.querySelector<HTMLElement>(selector);
  const all = (selector: string) => [...dialog.querySelectorAll<HTMLElement>(selector)];
  const surface = one(".vx-assistant-surface");
  const header = one(".vx-dialog__header");
  const transcript = one(".vx-assistant-transcript-box");
  if (!surface || !header || !transcript) return null;
  const scroller = one(".vx-assistant-transcript");
  const content = one(".vx-assistant-transcript-content");
  const viewport = transcript.getBoundingClientRect();
  const items: GlideElement[] = [];
  for (const child of content?.children ?? []) {
    if (!(child instanceof HTMLElement)) continue;
    const box = glideBox(child);
    if (box.top >= viewport.bottom) break;
    if (box.top + box.height > viewport.top) items.push({ el: child, box });
  }
  const collect = (elements: HTMLElement[]) => elements.map((el) => ({ el, box: glideBox(el) }));
  const jump = one(".vx-assistant-jump");
  const radius = (el: HTMLElement) => getComputedStyle(el).borderTopLeftRadius || "0px";
  return {
    surface: { el: surface, box: glideBox(surface) },
    header: { el: header, box: glideBox(header) },
    headerLeft: collect(all(".vx-dialog__header > .vx-dialog__title-icon, .vx-dialog__header > div:not(.vx-dialog__header-actions)")),
    headerRight: collect(all(".vx-dialog__header-actions, .vx-dialog__header [data-dialog-close]")),
    top: collect(all(".vx-assistant-bar, .vx-assistant-wake")),
    transcript: { el: transcript, box: glideBox(transcript) },
    jump: jump ? { el: jump, box: glideBox(jump) } : null,
    bottom: collect(all(".vx-assistant-approval, .vx-assistant-composer, .vx-dialog__error")),
    transcriptRadius: radius(one(".vx-assistant-transcript") ?? transcript),
    surfaceRadius: radius(surface),
    transcriptScrollTop: scroller?.scrollTop ?? 0,
    transcriptScrollHeight: scroller?.scrollHeight ?? glideBox(transcript).height,
    transcriptClientHeight: scroller?.clientHeight ?? glideBox(transcript).height,
    items,
  };
}

const glidePx = (value: number) => `${Math.abs(value) < 0.005 ? 0 : Math.round(value * 100) / 100}px`;

/** The two ends of the FLIP on one max-sized layout: the normal sheet placed
    inside it, and the maximized sheet itself. */
function buildGlideLayers(dialog: HTMLDialogElement, normal: GlideLayout, max: GlideLayout): GlideLayer[] {
  const layers: GlideLayer[] = [];
  const move = (dx: number, dy: number) => `translate(${glidePx(dx)}, ${glidePx(dy)})`;
  const surfaceNormal = normal.surface.box, surfaceMax = max.surface.box;
  const surfaceInset = `${glidePx(surfaceNormal.top - surfaceMax.top)} ${glidePx((surfaceMax.left + surfaceMax.width) - (surfaceNormal.left + surfaceNormal.width))} ${glidePx((surfaceMax.top + surfaceMax.height) - (surfaceNormal.top + surfaceNormal.height))} ${glidePx(surfaceNormal.left - surfaceMax.left)}`;
  const surfaceRadius = max.surfaceRadius || normal.surfaceRadius || "0px";
  layers.push({
    el: max.surface.el,
    normal: { clipPath: `inset(${surfaceInset} round ${surfaceRadius})` },
    max: { clipPath: `inset(0px 0px 0px 0px round ${surfaceRadius})` },
  });

  const headerNormal = normal.header.box, headerMax = max.header.box;
  const headerDy = headerNormal.top - headerMax.top;
  const headerLeft = Math.max(0, headerNormal.left - headerMax.left);
  const headerRight = Math.max(0, (headerMax.left + headerMax.width) - (headerNormal.left + headerNormal.width));
  layers.push({
    el: max.header.el,
    normal: {
      clipPath: `inset(0px ${glidePx(headerRight)} 0px ${glidePx(headerLeft)})`,
      transform: move(0, headerDy),
    },
    max: { clipPath: "inset(0px 0px 0px 0px)", transform: move(0, 0) },
  });

  const headerChildren = (first: GlideElement[], last: GlideElement[]) => {
    for (let index = 0; index < Math.min(first.length, last.length); index += 1) {
      const dx = first[index].box.left - last[index].box.left;
      const dy = (first[index].box.top - last[index].box.top) - headerDy;
      if (Math.abs(dx) < 0.01 && Math.abs(dy) < 0.01) continue;
      layers.push({
        el: last[index].el,
        normal: { transform: move(dx, dy) },
        max: { transform: move(0, 0) },
      });
    }
  };
  headerChildren(normal.headerLeft, max.headerLeft);
  headerChildren(normal.headerRight, max.headerRight);

  for (let index = 0; index < Math.min(normal.top.length, max.top.length); index += 1) {
    const dx = normal.top[index].box.left - max.top[index].box.left;
    const dy = normal.top[index].box.top - max.top[index].box.top;
    if (Math.abs(dx) < 0.01 && Math.abs(dy) < 0.01) continue;
    layers.push({
      el: max.top[index].el,
      normal: { transform: move(dx, dy) },
      max: { transform: move(0, 0) },
    });
  }

  const transcriptNormal = normal.transcript.box, transcriptMax = max.transcript.box;
  // Reveal the wider well symmetrically. Its contents move separately so
  // that centred prompts and the latest visible reply stay on their anchors.
  const transcriptLeft = Math.max(0, transcriptNormal.left - transcriptMax.left);
  const transcriptDy = transcriptNormal.top - transcriptMax.top;
  const transcriptRight = Math.max(0, transcriptMax.width - transcriptNormal.width - transcriptLeft);
  const transcriptBottom = Math.max(0, transcriptMax.height - transcriptNormal.height);
  const transcriptRadius = max.transcriptRadius || normal.transcriptRadius || "0px";
  if (transcriptLeft > 0.01 || Math.abs(transcriptDy) > 0.01
    || transcriptRight > 0.01 || transcriptBottom > 0.01) {
    layers.push({
      el: max.transcript.el,
      normal: {
        transform: move(0, transcriptDy),
        clipPath: `inset(0px ${glidePx(transcriptRight)} ${glidePx(transcriptBottom)} ${glidePx(transcriptLeft)} round ${transcriptRadius})`,
      },
      max: { transform: move(0, 0), clipPath: `inset(0px 0px 0px 0px round ${transcriptRadius})` },
    });
  }
  if (normal.jump && max.jump) {
    const ownDx = normal.jump.box.left - max.jump.box.left;
    const ownDy = (normal.jump.box.top - max.jump.box.top) - transcriptDy;
    if (Math.abs(ownDx) > 0.01 || Math.abs(ownDy) > 0.01) {
      layers.push({
        el: max.jump.el,
        normal: { transform: move(ownDx, ownDy) },
        max: { transform: move(0, 0) },
      });
    }
  }
  const firstBoxes = new Map(normal.items.map(({ el, box }) => [el, box]));
  for (const { el, box } of max.items) {
    const from = firstBoxes.get(el);
    if (!from || !box.width || !box.height) continue;
    const dx = from.left - box.left;
    const dy = from.top - box.top - transcriptDy;
    layers.push({
      el,
      normal: { transformOrigin: "top left", transform: `${move(dx, dy)} scale(${from.width / box.width}, ${from.height / box.height})` },
      max: { transformOrigin: "top left", transform: "translate(0px, 0px) scale(1, 1)" },
    });
  }
  const rim = dialog.querySelector<HTMLElement>(".vx-assistant-transcript-rim");
  if (rim) {
    const span = max.transcript.box.height - normal.transcript.box.height;
    if (span > 0.01) {
      const edge = Math.min(1, 1 / span);
      layers.push({
        el: rim,
        normal: { transform: move(0, -span), opacity: 1 },
        max: { transform: move(0, 0), opacity: 0 },
        frames: {
          maximize: [
            { offset: 0, transform: move(0, -span), opacity: 1 },
            { offset: 1 - edge, transform: move(0, -1), opacity: 1 },
            { offset: 1, transform: move(0, 0), opacity: 0 },
          ],
          restore: [
            { offset: 0, transform: move(0, 0), opacity: 0 },
            { offset: edge, transform: move(0, -1), opacity: 1 },
            { offset: 1, transform: move(0, -span), opacity: 1 },
          ],
        },
      });
    }
  }
  for (let index = 0; index < Math.min(normal.bottom.length, max.bottom.length); index += 1) {
    const a = normal.bottom[index].box, b = max.bottom[index].box;
    const dx = a.left - b.left, dy = a.top - b.top;
    if (!b.width || !b.height) continue;
    layers.push({
      el: max.bottom[index].el,
      normal: { transformOrigin: "top left", transform: `${move(dx, dy)} scale(${a.width / b.width}, ${a.height / b.height})` },
      max: { transformOrigin: "top left", transform: "translate(0px, 0px) scale(1, 1)" },
    });
  }
  return layers;
}

/** The clipped sheet loses its own border and shadow while it glides; a frame of
    thin edges and corners plus a shadow box redraws both with transforms only. */
function buildFrameLayers(dialog: HTMLDialogElement, normal: GlideLayout, max: GlideLayout): GlideLayer[] {
  const frame = dialog.querySelector<HTMLElement>(".vx-assistant-frame");
  const shadow = dialog.querySelector<HTMLElement>(".vx-assistant-shadow");
  const layers: GlideLayer[] = [];
  const normalBox = normal.surface.box, maxBox = max.surface.box;
  const left = normalBox.left - maxBox.left;
  const top = normalBox.top - maxBox.top;
  const right = (normalBox.left + normalBox.width) - (maxBox.left + maxBox.width);
  const bottom = (normalBox.top + normalBox.height) - (maxBox.top + maxBox.height);
  const style = getComputedStyle(max.surface.el);
  const shadows = splitShadowLayers(style.boxShadow || "");
  if (shadow) {
    const outerShadow = shadows.filter((part) => !/\binset\b/i.test(part));
    if (outerShadow.length) shadow.style.boxShadow = outerShadow.join(", ");
    const sx = maxBox.width > 0 ? normalBox.width / maxBox.width : 1;
    const sy = maxBox.height > 0 ? normalBox.height / maxBox.height : 1;
    const cx = (normalBox.left + normalBox.width / 2) - (maxBox.left + maxBox.width / 2);
    const cy = (normalBox.top + normalBox.height / 2) - (maxBox.top + maxBox.height / 2);
    layers.push({
      el: shadow,
      normal: { transform: `translate(${glidePx(cx)}, ${glidePx(cy)}) scale(${sx}, ${sy})` },
      max: { transform: "translate(0px, 0px) scale(1, 1)" },
    });
  }
  if (!frame) return layers;
  const border = Math.max(0.5, cssPx(style.borderTopWidth, 1));
  const radius = Math.max(0, Math.min(cssPx(max.surfaceRadius, 0), Math.min(maxBox.width, maxBox.height) / 2));
  const horizontal = Math.max(0, maxBox.width - 2 * radius);
  const vertical = Math.max(0, maxBox.height - 2 * radius);
  const sx = horizontal > 0 ? (normalBox.width - 2 * radius) / horizontal : 1;
  const sy = vertical > 0 ? (normalBox.height - 2 * radius) / vertical : 1;
  frame.style.color = style.borderTopColor || "";
  frame.style.setProperty("--vx-glide-border", `${border}px`);
  frame.style.setProperty("--vx-glide-radius", `${radius}px`);
  const move = (dx: number, dy: number) => `translate(${glidePx(dx)}, ${glidePx(dy)})`;
  const identity = "translate(0px, 0px)";
  const line = (selector: string, css: Partial<CSSStyleDeclaration>, normalTransform: string) => {
    const el = frame.querySelector<HTMLElement>(selector);
    if (!el) return;
    Object.assign(el.style, css);
    layers.push({ el, normal: { transform: normalTransform }, max: { transform: identity } });
  };
  line(".vx-assistant-frame__top", {
    left: `${radius}px`, top: "0px", width: `${horizontal}px`, height: `${border}px`,
  }, `translate(0px, ${glidePx(top)}) scaleX(${sx})`);
  const topRim = frame.querySelector<HTMLElement>(".vx-assistant-frame__top-rim");
  if (topRim) {
    const insetColors = shadows
      .filter((part) => /\binset\b/i.test(part))
      .map((part) => shadowColor(part))
      .filter((color): color is string => Boolean(color));
    topRim.style.backgroundImage = insetColors
      .map((color) => `linear-gradient(${color}, ${color})`)
      .join(", ");
  }
  line(".vx-assistant-frame__top-rim", {
    left: `${radius}px`, top: `${border}px`, width: `${horizontal}px`, height: "1px",
  }, `translate(0px, ${glidePx(top)}) scaleX(${sx})`);
  line(".vx-assistant-frame__bottom", {
    left: `${radius}px`, top: `${Math.max(0, maxBox.height - border)}px`, width: `${horizontal}px`, height: `${border}px`,
  }, `translate(0px, ${glidePx(bottom)}) scaleX(${sx})`);
  line(".vx-assistant-frame__left", {
    left: "0px", top: `${radius}px`, width: `${border}px`, height: `${vertical}px`,
  }, `translate(${glidePx(left)}, 0px) scaleY(${sy})`);
  line(".vx-assistant-frame__right", {
    left: `${Math.max(0, maxBox.width - border)}px`, top: `${radius}px`, width: `${border}px`, height: `${vertical}px`,
  }, `translate(${glidePx(right)}, 0px) scaleY(${sy})`);
  const corner = (selector: string, css: Partial<CSSStyleDeclaration>, dx: number, dy: number) => {
    const el = frame.querySelector<HTMLElement>(selector);
    if (!el) return;
    Object.assign(el.style, css);
    layers.push({ el, normal: { transform: move(dx, dy) }, max: { transform: identity } });
  };
  corner(".vx-assistant-frame__tl", { left: "0px", top: "0px" }, left, top);
  corner(".vx-assistant-frame__tr", { left: `${Math.max(0, maxBox.width - radius)}px`, top: "0px" }, right, top);
  corner(".vx-assistant-frame__bl", { left: "0px", top: `${Math.max(0, maxBox.height - radius)}px` }, left, bottom);
  corner(".vx-assistant-frame__br", {
    left: `${Math.max(0, maxBox.width - radius)}px`, top: `${Math.max(0, maxBox.height - radius)}px`,
  }, right, bottom);
  return layers;
}

function readGlideTime(value: string): number {
  const text = value.trim();
  if (text.endsWith("ms")) return Number.parseFloat(text) || 0;
  if (text.endsWith("s")) return (Number.parseFloat(text) || 0) * 1000;
  return 0;
}

function cssPx(value: string, fallback: number): number {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function splitShadowLayers(value: string): string[] {
  const layers: string[] = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < value.length; index += 1) {
    const char = value[index];
    if (char === "(") depth += 1;
    else if (char === ")") depth = Math.max(0, depth - 1);
    else if (char === "," && depth === 0) {
      layers.push(value.slice(start, index).trim());
      start = index + 1;
    }
  }
  const last = value.slice(start).trim();
  if (last) layers.push(last);
  return layers;
}

function shadowColor(layer: string): string | null {
  const cleaned = layer.replace(/\s+inset\s*$/i, "").trim();
  const match = /^(.*?)(?:\s+-?[\d.]+px){4}$/.exec(cleaned);
  return match ? match[1].trim() : null;
}

// Preserve a reader's position through rewrapping, or follow the latest reply
// if they were already at the end. Read the destination after layout, once.
function alignScroll(scroller: HTMLElement | null, from: GlideLayout) {
  if (!scroller) return;
  const range = Math.max(0, from.transcriptScrollHeight - from.transcriptClientHeight);
  const next = scroller.scrollHeight - scroller.clientHeight;
  scroller.scrollTop = !range || range - from.transcriptScrollTop <= 24 ? next : next * from.transcriptScrollTop / range;
}

export function useAssistantGlide(open: boolean, transcriptRef: RefObject<HTMLDivElement | null>) {
  const [maximized, setMaximized] = useState(false);
  // Restore glides on the maximized layout too and drops this class when it lands,
  // so the conversation never re-lays out from frame to frame.
  const [sheetMaximized, setSheetMaximized] = useState(false);
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const glideAnimationsRef = useRef<Animation[]>([]);
  const glideSourceRef = useRef<GlideLayout | null>(null);
  const glideTargetRef = useRef<"maximize" | "restore" | null>(null);
  const glideTimingRef = useRef({ duration: 0, easing: `cubic-bezier(${MOTION.easeTravel.join(", ")})` });
  const glideTokenRef = useRef(0);
  const glideNormalScrollRef = useRef<number | null>(null);

  const cancelGlide = useCallback(() => {
    glideTokenRef.current += 1;
    for (const animation of glideAnimationsRef.current) animation.cancel();
    glideAnimationsRef.current = [];
    dialogRef.current?.querySelector<HTMLElement>(".vx-assistant-surface")?.style.removeProperty("border-color");
    dialogRef.current?.removeAttribute("data-gliding");
  }, []);

  const toggleMaximized = useCallback(() => {
    const next = !maximized;
    const dialog = dialogRef.current;
    glideNormalScrollRef.current = null;
    if (dialog) {
      const wasSheetMax = sheetMaximized;
      cancelGlide();
      const style = getComputedStyle(dialog);
      const duration = readGlideTime(style.getPropertyValue("--duration-slow")) > 0 ? MOTION.glide.maxSeconds * 1000 : 0;
      const easing = `cubic-bezier(${MOTION.easeTravel.join(", ")})`;
      if (duration <= 0 || typeof Element === "undefined" || typeof Element.prototype.animate !== "function") {
        glideSourceRef.current = readGlideLayout(dialog);
        setMaximized(next);
        setSheetMaximized(next);
        return;
      }
      if (next && wasSheetMax) {
        setMaximized(true);
        return;
      }
      if (!next && !wasSheetMax) {
        setMaximized(false);
        return;
      }
      glideTimingRef.current = { duration, easing };
      glideSourceRef.current = readGlideLayout(dialog);
      glideTargetRef.current = next ? "maximize" : "restore";
    }
    setMaximized(next);
    if (next || !dialog) setSheetMaximized(next);
  }, [cancelGlide, maximized, sheetMaximized]);

  useLayoutEffect(() => {
    const target = glideTargetRef.current;
    if (!target) {
      if (glideSourceRef.current) {
        alignScroll(transcriptRef.current, glideSourceRef.current);
        glideSourceRef.current = null;
      }
      if (!sheetMaximized && glideNormalScrollRef.current !== null) {
        const pending = glideNormalScrollRef.current;
        glideNormalScrollRef.current = null;
        const scroller = transcriptRef.current;
        if (scroller) scroller.scrollTop = pending;
      }
      if (glideAnimationsRef.current.length) {
        for (const animation of glideAnimationsRef.current) animation.cancel();
        glideAnimationsRef.current = [];
      }
      dialogRef.current?.querySelector<HTMLElement>(".vx-assistant-surface")?.style.removeProperty("border-color");
      dialogRef.current?.removeAttribute("data-gliding");
      return;
    }
    const dialog = dialogRef.current;
    const source = glideSourceRef.current;
    const timing = glideTimingRef.current;
    glideTargetRef.current = null;
    glideSourceRef.current = null;
    if (!dialog || !source) {
      if (target === "restore") setSheetMaximized(false);
      return;
    }
    // Both width and height can change how messages wrap. On restore measure
    // the narrow layout before paint, then glide on the existing wide sheet.
    const scroller = transcriptRef.current;
    const restoring = target === "restore";
    if (restoring) dialog.classList.remove("vx-assistant-dialog--maximized");
    alignScroll(scroller, source);
    const destination = readGlideLayout(dialog);
    if (restoring) {
      glideNormalScrollRef.current = scroller?.scrollTop ?? 0;
      dialog.classList.add("vx-assistant-dialog--maximized");
      if (scroller) scroller.scrollTop = source.transcriptScrollTop;
    }
    if (!destination) {
      if (restoring) setSheetMaximized(false);
      return;
    }
    const normalLayout = restoring ? destination : source;
    const maxLayout = restoring ? source : destination;
    const layers = [
      ...buildGlideLayers(dialog, normalLayout, maxLayout),
      ...buildFrameLayers(dialog, normalLayout, maxLayout),
    ];
    maxLayout.surface.el.style.borderColor = "transparent";
    dialog.setAttribute("data-gliding", "true");
    const animations = layers.map((layer) => {
      const frames = layer.frames
        ? layer.frames[target]
        : target === "maximize" ? [layer.normal, layer.max] : [layer.max, layer.normal];
      return layer.el.animate(frames, { duration: timing.duration, easing: timing.easing, fill: "both" });
    });
    if (!animations.length) {
      maxLayout.surface.el.style.removeProperty("border-color");
      dialog.removeAttribute("data-gliding");
      if (target === "restore") setSheetMaximized(false);
      return;
    }
    glideAnimationsRef.current = animations;
    const token = glideTokenRef.current;
    void Promise.all(animations.map((animation) => animation.finished.catch(() => null))).then(() => {
      if (token !== glideTokenRef.current) return;
      if (target === "maximize") cancelGlide();
      else setSheetMaximized(false);
    });
  }, [cancelGlide, maximized, sheetMaximized, transcriptRef]);

  useEffect(() => cancelGlide, [cancelGlide]);

  useEffect(() => {
    if (open) return;
    cancelGlide();
    setSheetMaximized(maximized);
  }, [open, cancelGlide, maximized]);

  return { maximized, sheetMaximized, dialogRef, toggleMaximized };
}
