// SPDX-License-Identifier: GPL-3.0-only
/**
 * Holes in a container glass's frost (Apple's GlassEffectContainer).
 *
 * A glass control nested in a glass panel would sample only the panel's flat
 * fill: the panel's backdrop-filter makes it the control's backdrop root. The
 * panel's frost therefore lives on a layer of its own, masked open under each
 * control, so the control refracts the world behind the panel. Every glass
 * control is a pill, so a hole is one rectangle and two end circles; the
 * holes are added together and subtracted from one full layer.
 */

export interface GlassHole {
  x: number;
  y: number;
  width: number;
  height: number;
  /** How far the hole is open, 0–1; a container opens its holes gradually once a fading ancestor settles. */
  open?: number;
}

export interface GlassHoleMask {
  image: string;
  position: string;
  size: string;
  composite: string;
}

const FULL = "linear-gradient(#000 0 0)";
const px = (value: number) => `${Math.round(value * 100) / 100}px`;

/**
 * One mask for a set of pill holes, or null when none is open. A pill is a
 * middle rectangle and two half-disc caps that do not overlap, so a partly open
 * hole is evenly translucent.
 */
export function glassHoleMask(holes: readonly GlassHole[]): GlassHoleMask | null {
  const images = [FULL];
  const positions = ["0 0"];
  const sizes = ["100% 100%"];
  const add = (image: string, x: number, y: number, width: number, height: number) => {
    images.push(image);
    positions.push(`${px(x)} ${px(y)}`);
    sizes.push(`${px(width)} ${px(height)}`);
  };
  for (const hole of holes) {
    const { x, y, width, height } = hole;
    const open = Math.max(0, Math.min(1, hole.open ?? 1));
    if (!(width > 0) || !(height > 0) || open < 0.005) continue;
    const ink = open >= 0.995 ? "#000" : `rgb(0 0 0 / ${Math.round(open * 1000) / 1000})`;
    const fill = `linear-gradient(${ink} 0 0)`;
    const radius = Math.min(width, height) / 2;
    const cap = (at: string) => `radial-gradient(circle ${px(radius)} at ${at}, ${ink} calc(100% - .5px), transparent)`;
    if (width >= height) {
      if (width > height) add(fill, x + radius, y, width - radius * 2, height);
      add(cap("100% 50%"), x, y, radius, height);
      add(cap("0% 50%"), x + width - radius, y, radius, height);
    } else {
      add(fill, x, y + radius, width, height - radius * 2);
      add(cap("50% 100%"), x, y, width, radius);
      add(cap("50% 0%"), x, y + height - radius, width, radius);
    }
  }
  if (images.length === 1) return null;
  return {
    image: images.join(", "),
    position: positions.join(", "),
    size: sizes.join(", "),
    // The full layer (listed first, painted on top) keeps only what lies
    // outside the union of the holes below it.
    composite: ["subtract", ...images.slice(1).map(() => "add")].join(", "),
  };
}

const PROPERTIES = {
  image: "--vx-glass-holes",
  position: "--vx-glass-holes-position",
  size: "--vx-glass-holes-size",
  composite: "--vx-glass-holes-composite",
} as const;

/** Write the hole mask onto the element whose frost it cuts (or clear it). */
export function applyGlassHoles(target: HTMLElement, holes: readonly GlassHole[]): void {
  const mask = glassHoleMask(holes);
  for (const key of Object.keys(PROPERTIES) as (keyof typeof PROPERTIES)[]) {
    const name = PROPERTIES[key];
    if (!mask) {
      if (target.style.getPropertyValue(name)) target.style.removeProperty(name);
    } else if (target.style.getPropertyValue(name) !== mask[key]) {
      target.style.setProperty(name, mask[key]);
    }
  }
}

/**
 * The layout box of `child` in `container`'s border box. It walks offsetParents,
 * so a press transform on the child (or the container's own entrance
 * transform) does not move the hole.
 */
export function layoutBoxWithin(child: HTMLElement, container: HTMLElement): GlassHole | null {
  let x = 0;
  let y = 0;
  let node: HTMLElement | null = child;
  while (node && node !== container) {
    x += node.offsetLeft;
    y += node.offsetTop;
    const parent = node.offsetParent as HTMLElement | null;
    if (!parent) return null;
    if (parent !== container) {
      x += parent.clientLeft;
      y += parent.clientTop;
    }
    node = parent;
  }
  if (node !== container) return null;
  return { x: x + container.clientLeft, y: y + container.clientTop, width: child.offsetWidth, height: child.offsetHeight };
}

/**
 * True while an ancestor cuts what glass inside it can sample (Chromium's
 * backdrop root): opacity under 1, a filter, backdrop-filter, mask, clip-path
 * or blend, or a will-change for one. A hole opened there shows nothing, so the
 * controls would flatten while the ancestor fades and snap when it settles.
 */
export function insideBackdropRoot(element: Element): boolean {
  if (typeof getComputedStyle !== "function") return false;
  const set = (value: string | undefined) => Boolean(value) && value !== "none";
  for (let node = element.parentElement; node; node = node.parentElement) {
    const style = getComputedStyle(node);
    if ((style.opacity !== "" && Number(style.opacity) < 1)
      || set(style.filter) || set(style.backdropFilter) || set(style.clipPath) || set(style.maskImage)
      || (Boolean(style.mixBlendMode) && style.mixBlendMode !== "normal")
      || /\b(opacity|filter|backdrop-filter|mask|clip-path)\b/.test(style.willChange ?? "")) return true;
  }
  return false;
}

/** A CSS time custom property (such as --duration-slow) in milliseconds; 0 when unset. */
export function cssDurationMs(element: Element, name: string): number {
  if (typeof getComputedStyle !== "function") return 0;
  const match = /^(-?[\d.]+)(ms|s)$/.exec(getComputedStyle(element).getPropertyValue(name).trim());
  if (!match) return 0;
  return Math.max(0, Number(match[1]) * (match[2] === "s" ? 1000 : 1));
}

/** Shrink a hole so its edge stays under the control's own rim. */
export function insetHole(hole: GlassHole, inset: number): GlassHole {
  return {
    x: hole.x + inset,
    y: hole.y + inset,
    width: Math.max(0, hole.width - inset * 2),
    height: Math.max(0, hole.height - inset * 2),
  };
}
