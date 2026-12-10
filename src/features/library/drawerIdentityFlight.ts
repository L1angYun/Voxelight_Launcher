import { spring } from "motion";
import { MOTION } from "../../design/motion";

type Bounds = { x: number; y: number; width: number; height: number };
type PartName = "icon" | "name";
type Part = { bounds: Bounds; node: HTMLElement };
export type DrawerIdentity = { icon: Part; name: Part; element: HTMLElement };
export type DrawerIdentityFlight = { cancel: () => void; position: (part: PartName) => Bounds };

const springStepMs = 8;

export function readDrawerIdentity(
  element: HTMLElement | null | undefined,
  place: "card" | "header",
  project: (bounds: Bounds, part: PartName) => Bounds = (bounds) => bounds,
): DrawerIdentity | undefined {
  const icon = element?.querySelector<HTMLElement>(".vx-instance-icon");
  const name = element?.querySelector<HTMLElement>(place === "card" ? ".vx-instance-card__name" : "h1");
  if (!element || !icon || !name) return;
  // Batch all layout/style reads before cloning and applying inline styles.
  const iconRect = icon.getBoundingClientRect();
  const nameRect = name.getBoundingClientRect();
  const iconStyle = getComputedStyle(icon);
  const nameStyle = getComputedStyle(name);
  const measurements = [
    { target: icon, bounds: project(iconRect, "icon"), style: iconStyle },
    { target: name, bounds: project(nameRect, "name"), style: nameStyle },
  ];
  if (measurements.some(({ bounds }) => !bounds.width || !bounds.height)) return;
  const parts = measurements.map(({ target, bounds, style }) => {
    const node = target.cloneNode(true) as HTMLElement;
    node.removeAttribute("id");
    node.removeAttribute("tabindex");
    Object.assign(node.style, {
      width: style.width, height: style.height, maxWidth: "none", margin: "0",
      font: style.font, letterSpacing: style.letterSpacing, color: style.color,
      display: style.display, whiteSpace: style.whiteSpace, overflowWrap: style.overflowWrap,
      webkitBoxOrient: style.webkitBoxOrient, webkitLineClamp: style.webkitLineClamp,
    });
    return { bounds, node };
  });
  return { icon: parts[0], name: parts[1], element };
}

export function flyDrawerIdentity(
  host: HTMLElement,
  from: DrawerIdentity,
  to: DrawerIdentity,
  direction: "open" | "close",
  layer: HTMLElement,
  onFinish: () => void,
  precomputedHostBounds?: Bounds,
): DrawerIdentityFlight {
  const hostBounds = precomputedHostBounds ?? host.getBoundingClientRect();
  const ghost = document.createElement("div");
  ghost.className = "vx-drawer-identity-flight";
  ghost.dataset.direction = direction;
  ghost.setAttribute("aria-hidden", "true");
  const generator = spring({ keyframes: [0, 1], ...MOTION.identity });
  const progress = [0];
  for (let time = springStepMs; ; time += springStepMs) {
    const sample = generator.next(time);
    progress.push(sample.value);
    if (sample.done) break;
  }
  progress[progress.length - 1] = 1;
  const duration = (progress.length - 1) * springStepMs;
  const backing = document.createElement("span");
  backing.className = "vx-drawer-identity-flight__backing";
  const parts = (["icon", "name"] as const).map((key) => {
    const start = from[key].bounds;
    const end = to[key].bounds;
    const piece = document.createElement("div");
    piece.dataset.flightPart = key;
    ghost.append(piece);
    const transform = (x: number, y: number, scaleX: number, scaleY: number) =>
      `translate(${x}px, ${y}px) scale(${scaleX}, ${scaleY})`;
    const frames = progress.map((value) => {
      // Rise toward the header before crossing its tab rail. The return
      // follows the same curve downhill, with the spring driving both.
      const vertical = direction === "open" ? value * (2 - value) : value * value;
      return { transform: transform(
        start.x + (end.x - start.x) * value - hostBounds.x,
        start.y + (end.y - start.y) * vertical - hostBounds.y,
        (start.width + (end.width - start.width) * value) / end.width,
        (start.height + (end.height - start.height) * value) / end.height,
      ) };
    });
    Object.assign(piece.style, { width: `${end.width}px`, height: `${end.height}px`, transform: frames[0].transform });
    if (key === "icon") {
      // The card can have a custom icon before the header's read resolves.
      // Fly the image already on screen and size it with the moving box.
      Object.assign(from.icon.node.style, { width: "100%", height: "100%" });
      piece.append(from.icon.node);
    } else {
      to.name.node.style.position = "relative";
      piece.append(backing, to.name.node);
      // Keep the name anchored at the same position as its type size and wrapping change.
      const original = from[key].node;
      Object.assign(original.style, {
        position: "absolute", inset: "0 auto auto 0", transformOrigin: "0 0",
        transform: transform(0, 0, end.width / start.width, end.height / start.height),
      });
      piece.append(original);
    }
    return { piece, frames };
  });
  from.element.setAttribute("data-drawer-identity-hidden", "");
  to.element.setAttribute("data-drawer-identity-hidden", "");
  layer.setAttribute("data-identity-flying", "");
  host.append(ghost);
  const animations = parts.map(({ piece, frames }) => piece.animate(frames, { duration, fill: "both" }));
  animations.push(backing.animate([
    { opacity: 0, offset: 0 }, { opacity: 1, offset: .12 },
    { opacity: 1, offset: .48 }, { opacity: 0, offset: .75 }, { opacity: 0, offset: 1 },
  ], { duration, fill: "both" }));
  const name = parts[1].piece;
  const handoff = [
    { opacity: 0, offset: 0 }, { opacity: 0, offset: .3 },
    { opacity: 1, offset: .5 }, { opacity: 1, offset: 1 },
  ];
  animations.push(to.name.node.animate(handoff, { duration, fill: "both" }));
  animations.push(from.name.node.animate(handoff.map((frame) => ({ ...frame, opacity: 1 - frame.opacity })), { duration, fill: "both" }));
  let frame = 0;
  const finish = () => {
    cancelAnimationFrame(frame);
    window.removeEventListener("resize", finish);
    for (const animation of animations) animation.cancel();
    ghost.remove();
    from.element.removeAttribute("data-drawer-identity-hidden");
    to.element.removeAttribute("data-drawer-identity-hidden");
    layer.removeAttribute("data-identity-flying");
    onFinish();
  };
  window.addEventListener("resize", finish);
  animations[0].onfinish = () => {
    // Let the compositor paint the final flight position before revealing the identity.
    frame = requestAnimationFrame(finish);
  };
  return {
    cancel: finish,
    position: (part) => parts[part === "icon" ? 0 : 1].piece.getBoundingClientRect(),
  };
}
