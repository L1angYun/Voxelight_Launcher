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
  transcriptContentHeight: number;
  transcriptPaddingTop: number;
  transcriptPaddingBottom: number;
  emptyHeight: number | null;
}
interface GlideLayer {
  el: HTMLElement;
  normal: Keyframe;
  max: Keyframe;
  frames?: { maximize: Keyframe[]; restore: Keyframe[] };
}
interface GlideMetrics {
  dialogWidth: number;
  space6: number;
  space7: number;
  fontSize: number;
  viewportWidth: number;
  viewportHeight: number;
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
  const empty = one(".vx-assistant-empty");
  const scrollerStyle = scroller ? getComputedStyle(scroller) : null;
  const content = scroller?.querySelector<HTMLElement>(".vx-assistant-transcript-content") ?? null;
  const paddingTop = scrollerStyle ? cssPx(scrollerStyle.paddingTop, 0) : 0;
  const paddingBottom = scrollerStyle ? cssPx(scrollerStyle.paddingBottom, 0) : 0;
  let contentHeight = scroller?.scrollHeight ?? glideBox(transcript).height;
  if (scroller && !empty && scroller.scrollHeight <= scroller.clientHeight && content && content.children.length > 0) {
    const contentTop = content.getBoundingClientRect().top;
    let bottom = contentTop;
    for (const child of content.children) bottom = Math.max(bottom, child.getBoundingClientRect().bottom);
    contentHeight = paddingTop + (bottom - contentTop) + paddingBottom;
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
    transcriptContentHeight: contentHeight,
    transcriptPaddingTop: paddingTop,
    transcriptPaddingBottom: paddingBottom,
    emptyHeight: empty ? glideBox(empty).height : null,
  };
}

const glidePx = (value: number) => `${Math.abs(value) < 0.005 ? 0 : Math.round(value * 100) / 100}px`;

/** The two ends of the FLIP on one max-sized layout: the normal sheet placed
    inside it, and the maximized sheet itself. */
function buildGlideLayers(dialog: HTMLDialogElement, normal: GlideLayout, max: GlideLayout, contentDy: number): GlideLayer[] {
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
  const transcriptDx = transcriptNormal.left - transcriptMax.left;
  const transcriptDy = transcriptNormal.top - transcriptMax.top;
  const transcriptRight = Math.max(0, transcriptMax.width - transcriptNormal.width);
  const transcriptBottom = Math.max(0, transcriptMax.height - transcriptNormal.height);
  const transcriptRadius = max.transcriptRadius || normal.transcriptRadius || "0px";
  if (Math.abs(transcriptDx) > 0.01 || Math.abs(transcriptDy) > 0.01
    || transcriptRight > 0.01 || transcriptBottom > 0.01) {
    layers.push({
      el: max.transcript.el,
      normal: {
        transform: move(transcriptDx, transcriptDy),
        clipPath: `inset(0px ${glidePx(transcriptRight)} ${glidePx(transcriptBottom)} 0px round ${transcriptRadius})`,
      },
      max: { transform: move(0, 0), clipPath: `inset(0px 0px 0px 0px round ${transcriptRadius})` },
    });
  }
  if (normal.jump && max.jump) {
    const ownDx = (normal.jump.box.left - max.jump.box.left) - transcriptDx;
    const ownDy = (normal.jump.box.top - max.jump.box.top) - transcriptDy;
    if (Math.abs(ownDx) > 0.01 || Math.abs(ownDy) > 0.01) {
      layers.push({
        el: max.jump.el,
        normal: { transform: move(ownDx, ownDy) },
        max: { transform: move(0, 0) },
      });
    }
  }
  const content = dialog.querySelector<HTMLElement>(".vx-assistant-transcript-content");
  if (content && Math.abs(contentDy) > 0.01) {
    layers.push({
      el: content,
      normal: { transform: move(0, contentDy) },
      max: { transform: move(0, 0) },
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
    const dx = normal.bottom[index].box.left - max.bottom[index].box.left;
    const dy = normal.bottom[index].box.top - max.bottom[index].box.top;
    if (Math.abs(dx) < 0.01 && Math.abs(dy) < 0.01) continue;
    layers.push({
      el: max.bottom[index].el,
      normal: { transform: move(dx, dy) },
      max: { transform: move(0, 0) },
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

function readGlideMetrics(dialog: HTMLDialogElement): GlideMetrics {
  const style = getComputedStyle(dialog);
  return {
    dialogWidth: cssPx(style.getPropertyValue("--dialog-width-xl"), 800),
    space6: cssPx(style.getPropertyValue("--space-6"), 32),
    space7: cssPx(style.getPropertyValue("--space-7"), 48),
    fontSize: cssPx(style.fontSize, 16),
    viewportWidth: window.innerWidth,
    viewportHeight: window.innerHeight,
  };
}

function maxSurfaceBox(metrics: GlideMetrics): GlideBox {
  const width = Math.max(0, Math.min(
    metrics.viewportWidth - metrics.space6,
    metrics.viewportWidth - 6 - 2 * metrics.fontSize,
  ));
  const height = Math.max(0, metrics.viewportHeight - metrics.space6);
  return {
    left: (metrics.viewportWidth - width) / 2,
    top: (metrics.viewportHeight - height) / 2,
    width,
    height,
  };
}

/** The 800x640 sheet sits centred for the same reason the window one does, and
    its reading column is the same width, so its boxes follow from the max ones. */
function normalLayoutFromMax(max: GlideLayout, metrics: GlideMetrics): GlideLayout {
  const width = Math.min(metrics.dialogWidth, max.surface.box.width);
  const height = Math.min(640, metrics.viewportHeight - metrics.space7 - metrics.space6);
  const maxSurface = max.surface.box;
  const centerX = maxSurface.left + maxSurface.width / 2;
  const centerY = maxSurface.top + maxSurface.height / 2;
  const surface: GlideBox = { left: centerX - width / 2, top: centerY - height / 2, width, height };
  return projectLayout(max, surface);
}

function maxLayoutFromNormal(normal: GlideLayout, metrics: GlideMetrics): GlideLayout {
  return projectLayout(normal, maxSurfaceBox(metrics));
}

// The reading width stays fixed. The header controls follow their respective
// corners and the composer follows the bottom edge in either direction.
function projectLayout(source: GlideLayout, surface: GlideBox): GlideLayout {
  const before = source.surface.box;
  const top = surface.top - before.top;
  const bottom = top + surface.height - before.height;
  const left = surface.left - before.left;
  const right = left + surface.width - before.width;
  const move = (x: number, y: number) => ({ el, box }: GlideElement): GlideElement => ({
    el, box: { ...box, left: box.left + x, top: box.top + y },
  });
  const header = move(left, top)(source.header);
  header.box.width += right - left;
  const transcript = move(0, top)(source.transcript);
  transcript.box.height += bottom - top;
  return {
    ...source,
    surface: { el: source.surface.el, box: surface },
    header,
    headerLeft: source.headerLeft.map(move(left, top)),
    headerRight: source.headerRight.map(move(right, top)),
    top: source.top.map(move(0, top)),
    transcript,
    jump: source.jump && move(0, bottom)(source.jump),
    bottom: source.bottom.map(move(0, bottom)),
  };
}

function centeredEmptyOffset(layout: GlideLayout): number | null {
  if (layout.emptyHeight === null) return null;
  const inner = Math.max(0, layout.transcript.box.height - layout.transcriptPaddingTop - layout.transcriptPaddingBottom);
  return layout.emptyHeight <= inner
    ? layout.transcriptPaddingTop + (inner - layout.emptyHeight) / 2
    : layout.transcriptPaddingTop;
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
  const glideTimingRef = useRef({ duration: 0, easing: `cubic-bezier(${MOTION.ease.join(", ")})` });
  const glideMetricsRef = useRef<GlideMetrics | null>(null);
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
      const duration = readGlideTime(style.getPropertyValue("--duration-slow"));
      const easing = style.getPropertyValue("--ease-out").trim() || `cubic-bezier(${MOTION.ease.join(", ")})`;
      if (duration <= 0 || typeof Element === "undefined" || typeof Element.prototype.animate !== "function") {
        if (!next && wasSheetMax) {
          const source = readGlideLayout(dialog);
          const metrics = readGlideMetrics(dialog);
          if (source && metrics) {
            const normal = normalLayoutFromMax(source, metrics);
            const limit = Math.max(0, source.transcriptContentHeight - normal.transcript.box.height);
            const pinned = source.transcriptScrollHeight - source.transcriptScrollTop - source.transcriptClientHeight <= 24;
            glideNormalScrollRef.current = pinned
              ? limit
              : Math.min(Math.max(source.transcriptScrollTop, 0), limit);
          }
        }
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
      glideMetricsRef.current = readGlideMetrics(dialog);
      glideSourceRef.current = readGlideLayout(dialog);
      glideTargetRef.current = next ? "maximize" : "restore";
    }
    setMaximized(next);
    if (next || !dialog) setSheetMaximized(next);
  }, [cancelGlide, maximized, sheetMaximized]);

  useLayoutEffect(() => {
    const target = glideTargetRef.current;
    if (!target) {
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
    const metrics = glideMetricsRef.current;
    glideTargetRef.current = null;
    glideSourceRef.current = null;
    if (!dialog || !source || !metrics) {
      if (target === "restore") setSheetMaximized(false);
      return;
    }
    let normalLayout: GlideLayout | null;
    let maxLayout: GlideLayout | null;
    if (target === "maximize") {
      normalLayout = source;
      maxLayout = maxLayoutFromNormal(source, metrics);
    } else {
      maxLayout = source;
      normalLayout = normalLayoutFromMax(maxLayout, metrics);
    }
    if (!normalLayout || !maxLayout) {
      if (target === "restore") setSheetMaximized(false);
      return;
    }
    const maxHeight = maxLayout.transcript.box.height;
    const normalHeight = normalLayout.transcript.box.height;
    const scrollHeight = source.transcriptContentHeight;
    const sourceScroll = source.transcriptScrollTop;
    const pinned = scrollHeight - sourceScroll - source.transcriptClientHeight <= 24;
    const maxLimit = Math.max(0, scrollHeight - maxHeight);
    const normalLimit = Math.max(0, scrollHeight - normalHeight);
    const emptyNormal = centeredEmptyOffset(normalLayout);
    const emptyMax = centeredEmptyOffset(maxLayout);
    let contentDy = 0;
    if (emptyNormal !== null && emptyMax !== null) {
      contentDy = emptyNormal - emptyMax;
    } else if (target === "maximize") {
      const maxScroll = pinned ? maxLimit : Math.min(Math.max(sourceScroll, 0), maxLimit);
      contentDy = maxScroll - sourceScroll;
    } else {
      const normalScroll = pinned ? normalLimit : Math.min(Math.max(sourceScroll, 0), normalLimit);
      contentDy = sourceScroll - normalScroll;
      glideNormalScrollRef.current = normalScroll;
    }
    const layers = [
      ...buildGlideLayers(dialog, normalLayout, maxLayout, contentDy),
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
