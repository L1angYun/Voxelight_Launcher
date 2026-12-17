// SPDX-License-Identifier: GPL-3.0-only
//
// The app icon: a freestanding cube in a 2:1 dimetric view, mostly flat with one gentle gradient per face:
// a warm-white top, an accent-blue left face and a deeper accent-blue right face.
// Every size has its own drawing instead of a scaled copy of a larger one:
//   16 and 20 px  pixel cubes drawn pixel by pixel (14 x 15 and 18 x 19), no anti-aliasing
//   24 to 48 px   whole-pixel drawings with a 1 px #5a8fd6 rim on the top's back edges, so the cube holds its
//                 outline on both light and dark taskbars (30 to 48 px add a soft step pixel to the staircase)
//   64 px         a hinted vector with a tonal edge instead of a rim
//   master        128 and 256 px, about 89% of the canvas, with a soft contact shadow
// scripts/build-icons.mjs writes these drawings to this folder and builds the .ico and .png files.

const f = n => +n.toFixed(3);

// Palette (shared by every size).
export const PAL = {
  // Top: warm white at the front, settling to the brand text white, a touch deeper (still warm) at the far corner.
  top: [[0, "#f7f3ec"], [0.5, "#efede9"], [1, "#ece9e3"]],
  topFlat: "#efede9",
  glow: "#fbf8f2",
  // Rim on the top's two back edges at 16 to 48 px: opaque brand-hue blue, a lit edge on dark and an outline on light.
  rim: "#5a8fd6",
  // Tonal edge at 64 px and up: bevel colour at the apex and at the side corners, and the inner tone it softens through.
  bevelApex: "#8fb0dc", bevelCorner: "#b4c9e6", bevelInner: "#d6dce6",
  // Side faces: one linear gradient each, perpendicular to the top edge. "hi" is the lit edge under the top.
  leftHi: "#a9d4fc", left: [[0, "#42a6f6"], [0.45, "#2088e0"], [1, "#1576d6"]],
  rightHi: "#8fb4ee", right: [[0, "#2766b9"], [0.5, "#225dae"], [1, "#1f5aaa"]],
  frontEdge: "#d7eaff",
  shadow: "#06101c",
};

const unit = v => { const l = Math.hypot(v[0], v[1]); return [v[0] / l, v[1] / l]; };
function roundedPath(pts, radii) {
  const n = pts.length;
  let d = "";
  for (let i = 0; i < n; i++) {
    const p = pts[i], a = pts[(i + n - 1) % n], b = pts[(i + 1) % n], r = radii[i];
    if (!r) { d += (i === 0 ? "M" : "L") + f(p[0]) + " " + f(p[1]) + " "; continue; }
    const ua = unit([a[0] - p[0], a[1] - p[1]]), ub = unit([b[0] - p[0], b[1] - p[1]]);
    const A = [p[0] + ua[0] * r, p[1] + ua[1] * r], B = [p[0] + ub[0] * r, p[1] + ub[1] * r];
    d += (i === 0 ? "M" : "L") + f(A[0]) + " " + f(A[1]) + " Q" + f(p[0]) + " " + f(p[1]) + " " + f(B[0]) + " " + f(B[1]) + " ";
  }
  return d + "Z";
}
const poly = pts => "M" + pts.map(p => f(p[0]) + " " + f(p[1])).join(" L") + " Z";
const stops = arr => arr.map(([off, col, op]) => `<stop offset="${f(off)}" stop-color="${col}"${op != null && op !== 1 ? ` stop-opacity="${f(op)}"` : ""}/>`).join("");

const hex2 = h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16));
const rgb2hex = a => "#" + a.map(v => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join("");
export function mix(a, b, t) {
  const A = hex2(a), B = hex2(b);
  return rgb2hex(A.map((v, i) => v + (B[i] - v) * t));
}
// Colour of a gradient stop list at offset v (0..1), linear in sRGB like SVG.
export function sample(arr, v) {
  v = Math.max(0, Math.min(1, v));
  for (let i = 1; i < arr.length; i++) {
    if (v <= arr[i][0]) { const [o0, c0] = arr[i - 1], [o1, c1] = arr[i]; return mix(c0, c1, o1 > o0 ? (v - o0) / (o1 - o0) : 0); }
  }
  return arr[arr.length - 1][1];
}

// Pixel staircase of the top's back edges: the first filled row of every column, for a 2:1 edge whose
// apex T sits on a whole pixel row and whose centre cx is on a pixel line.
function staircase(cx, y0, w, t) {
  const xL = cx - w, xR = cx + w, top = {};
  for (let c = xL; c < cx; c++) {
    const yl = y0 + (cx - (c + 0.5)) * t / w;
    top[c] = Math.floor(yl + 0.25 + 1e-9);
    top[2 * cx - 1 - c] = top[c];
  }
  return { xL, xR, top };
}

// Hand-drawn pixel cube for 16 and 20 px. Odd width 2*half+1: a centre column c carries the apex, the top's front
// corner and the bottom point, each a single pixel. ks[d] is the rim row of the columns c-d and c+d (d = 0 is the
// centre column). The 2:1 back edges run 1, 2, 2, ... pixels from the apex; the last run at each side corner is 3 pixels
// (15 and 19 px wide are not 4k+1), which keeps the top at 7 and 9 rows, so the sides keep the 24 px proportion and a
// 1 px row stays free under the bottom point. The front edges of the top and the bottom edges mirror the back edges.
// The centre column is part of the left face (the front vertical edge is the pixel line between c and c+1).
// Face tones come from the continuous geometry (distance of the pixel centre below the face's true top edge), so
// the gradient runs smoothly across columns instead of in 2-column steps.
export function pixelCube(o) {
  const C = { ...PAL, ...(o.pal ?? {}) };
  const { N, x0, y0 = 0, ks, H } = o;
  // even: no centre column; the columns c-1-d and c+d share ks[d], the apex, front corner and bottom are 2 px wide and
  // the front vertical edge is the pixel line x = c.
  const even = !!o.even, half = even ? ks.length : ks.length - 1, c = x0 + half, K = ks[ks.length - 1];
  const X = even ? c : c + 0.5, Fy = y0 + 2 * K + 1 + (even ? 0.25 : 0); // centre line; true top edge of the sides at X
  const grid = {}; // "x,y" -> [colour, opacity]
  const put = (x, y, col, op = 1) => {
    if (!Number.isFinite(x) || !Number.isFinite(y)) throw new RangeError("Invalid pixel cube coordinate");
    grid[x + "," + y] = [col, op];
  };
  const face = (x, y, arr, hiCol, firstRow) => {
    const dist = y + 0.5 - (Fy - Math.abs(x + 0.5 - X) * 0.5);
    const col = sample(arr, dist / (H - 0.5));
    return firstRow && o.hi ? mix(col, hiCol, o.hi) : col;
  };
  const bottom = {};
  for (let d = 0; d < ks.length; d++) {
    const s0 = 2 * K + 1 - ks[d]; // first side row (relative to y0)
    for (const x of even ? [c - 1 - d, c + d] : d === 0 ? [c] : [c - d, c + d]) {
      const rimY = y0 + ks[d];
      put(x, rimY, C.rim);
      for (let y = rimY + 1; y < y0 + s0; y++) put(x, y, C.topFlat);
      for (let y = y0 + s0; y < y0 + s0 + H; y++) {
        put(x, y, (even ? x < c : x <= c) ? face(x, y, C.left, C.leftHi, y === y0 + s0) : face(x, y, C.right, C.rightHi, y === y0 + s0));
      }
      bottom[x] = y0 + s0 + H - 1;
    }
  }
  // Optional contact shadow: one faint row under the bottom edges.
  if (o.shadowOp) for (const [x, y] of Object.entries(bottom)) if (y + 1 < N) put(+x, y + 1, C.shadow, o.shadowOp);
  const groups = {};
  for (const [k, [col, op]] of Object.entries(grid)) {
    const [x, y] = k.split(",").map(Number), key = col + "|" + op;
    (groups[key] ??= []).push(`M${x} ${y}h1v1h-1z`);
  }
  const paths = Object.entries(groups).map(([key, cells]) => {
    const [col, op] = key.split("|");
    return `<path d="${cells.join("")}" fill="${col}"${+op !== 1 ? ` fill-opacity="${f(+op)}"` : ""}/>`;
  }).join("\n  ");
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${N}" height="${N}" viewBox="0 0 ${N} ${N}" shape-rendering="crispEdges">
  ${paths}
</svg>
`;
}

export function cube(o) {
  if (o.pixelArt) return pixelCube(o);
  const C = { ...PAL, ...(o.pal ?? {}) };
  const { N, cx, y0, w, t, H } = o;
  const T = [cx, y0], L = [cx - w, y0 + t], R = [cx + w, y0 + t], F = [cx, y0 + 2 * t];
  const LL = [cx - w, y0 + t + H], LR = [cx + w, y0 + t + H], B = [cx, y0 + 2 * t + H];
  const rr = o.r ?? [6, 6, 6, 6, 6, 6]; // T, R, LR, B, LL, L
  let sil, st = null;
  if (o.pix) {
    // Staircase top (no anti-aliasing), rounded bottom corners.
    st = staircase(cx, y0, w, t);
    const pts = [], rad = [];
    for (let c = st.xL; c < st.xR; c++) {
      if (c === st.xL || st.top[c] !== st.top[c - 1]) { pts.push([c, st.top[c]]); rad.push(0); }
      if (c === st.xR - 1 || st.top[c + 1] !== st.top[c]) { pts.push([c + 1, st.top[c]]); rad.push(0); }
    }
    pts.push(LR, B, LL); rad.push(rr[2], rr[3], rr[4]);
    sil = roundedPath(pts, rad);
  } else {
    sil = roundedPath([T, R, LR, B, LL, L], rr);
  }
  const k = H * w / (w * w + t * t);        // perpendicular depth factor for side gradients
  const d = H * w / Math.hypot(w, t);        // perpendicular depth of a side face in px
  const id = s => `${s}${N}`;
  // Side gradient: lit edge (hi at hiOp, fading to the face colour over `hi` px), then the face gradient.
  const side = (hiCol, arr) => {
    const hb = (o.hi ?? 0) / d;
    const a = arr.map(([off, col]) => [hb + off * (1 - hb), col]);
    return stops(hb > 0 ? [[0, mix(hiCol, arr[0][1], 1 - (o.hiOp ?? 0.4))], ...a] : a);
  };
  const topStops = o.flatTop ? [[0, C.topFlat], [1, C.topFlat]] : C.top;
  let defs = `
  <clipPath id="${id("sil")}"><path d="${sil}"/></clipPath>
  <linearGradient id="${id("gl")}" gradientUnits="userSpaceOnUse" x1="${f(L[0])}" y1="${f(L[1])}" x2="${f(L[0] - t * k)}" y2="${f(L[1] + w * k)}">${side(C.leftHi, C.left)}</linearGradient>
  <linearGradient id="${id("gr")}" gradientUnits="userSpaceOnUse" x1="${f(R[0])}" y1="${f(R[1])}" x2="${f(R[0] + t * k)}" y2="${f(R[1] + w * k)}">${side(C.rightHi, C.right)}</linearGradient>
  <linearGradient id="${id("gt")}" gradientUnits="userSpaceOnUse" x1="${f(F[0])}" y1="${f(F[1])}" x2="${f(T[0])}" y2="${f(T[1])}">${stops(topStops)}</linearGradient>`;
  let body = "";
  // Contact shadow only: the cube's footprint, nudged down and lightly blurred, so it peeks out under the bottom edges.
  if (o.shadow === "contact") {
    const sc = o.shadowScale ?? 1, dy = o.shadowDy ?? 1, cyb = B[1] - t;
    const fp = [[cx, cyb - t * sc + dy], [cx + w * sc, cyb + dy], [cx, cyb + t * sc + dy], [cx - w * sc, cyb + dy]];
    defs += `
  <filter id="${id("sc")}" x="-20%" y="-40%" width="140%" height="180%"><feGaussianBlur stdDeviation="${o.shadowBlur ?? 1}"/></filter>`;
    body += `
  <path d="${roundedPath(fp, [0, rr[2], rr[3], rr[4]])}" fill="${C.shadow}" opacity="${o.shadowOp ?? 0.3}" filter="url(#${id("sc")})"/>`;
  }
  // Cube faces, painted back to front inside the silhouette, the top's overpaint along its true front edges.
  body += `
  <g clip-path="url(#${id("sil")})">
    <path d="${sil}" fill="url(#${id("gr")})"/>
    <path d="${poly([L, F, [B[0], B[1] + 4], [LL[0] - 4, LL[1] + 4]])}" fill="url(#${id("gl")})"/>
    <path d="${poly([[T[0], T[1] - 4], [R[0] + 4, R[1] - 4 * t / w], F, [L[0] - 4, L[1] - 4 * t / w]])}" fill="url(#${id("gt")})"/>`;
  if (o.frontEdge) {
    const e = o.frontEdge, fade = o.edgeFade ?? 0.5;
    defs += `
  <linearGradient id="${id("ge")}" gradientUnits="userSpaceOnUse" x1="0" y1="${f(F[1])}" x2="0" y2="${f(B[1])}">${stops([
      [0, C.frontEdge, o.edgeOp ?? 0.35], [fade, C.frontEdge, 0]])}</linearGradient>`;
    body += `
    <rect x="${f(o.frontEdgeAlign === "left" ? cx - e : cx - e / 2)}" y="${f(F[1])}" width="${f(e)}" height="${f(H)}" fill="url(#${id("ge")})"/>`;
  }
  if (o.topGlow) {
    const cy = y0 + t * (o.topGlowY ?? 1.05);
    defs += `
  <radialGradient id="${id("tg")}" gradientUnits="userSpaceOnUse" cx="${f(cx)}" cy="${f(cy)}" r="${f(w)}" gradientTransform="translate(0 ${f(cy)}) scale(1 ${f(t / w)}) translate(0 ${f(-cy)})">${stops([[0, C.glow, o.topGlow], [1, C.glow, 0]])}</radialGradient>`;
    body += `
    <path d="${poly([T, R, F, L])}" fill="url(#${id("tg")})"/>`;
  }
  // Along-edge colour of the tonal edge: darkest at the apex, lighter towards the side corners.
  if (o.bevel) defs += `
  <linearGradient id="${id("bv")}" gradientUnits="userSpaceOnUse" x1="${f(L[0])}" y1="0" x2="${f(R[0])}" y2="0">${stops([
    [0, C.bevelCorner], [0.5 - (o.bevel.apexSpan ?? 0), C.bevelApex], [0.5 + (o.bevel.apexSpan ?? 0), C.bevelApex], [1, C.bevelCorner]])}</linearGradient>`;
  let after = ""; // drawn outside the silhouette clip
  if (st) {
    let cells = "";
    for (let c = st.xL; c < st.xR; c++) cells += `M${c} ${st.top[c]}h1v1h-1z`;
    if (o.bevel) {
      // Tonal edge in pixel mode: the outermost pixel row carries the bevel colour (apex to corners), the next row
      // softens it through the inner tone into the top.
      let inner = "";
      for (let c = st.xL; c < st.xR; c++) inner += `M${c} ${st.top[c] + 1}h1v1h-1z`;
      body += `
    <path d="${inner}" fill="${C.bevelInner}" fill-opacity="${o.bevel.innerOp ?? 0.6}"/>
    <path d="${cells}" fill="url(#${id("bv")})"/>`;
    } else {
      body += `
    <path d="${cells}" fill="${C.rim}"/>`;
    }
    const rimFill = o.bevel ? `url(#${id("bv")})` : C.rim;
    // Hand anti-aliasing (optional): at every step a faint rim pixel outside the inner column of the run (over the
    // background) and a faint rim pixel inside the outer column (over the top).
    let out = "", inn = "";
    for (let c = st.xL; c < st.xR; c++) {
      const innerC = c < cx ? c + 1 : c - 1, outer = c < cx ? c - 1 : c + 1;
      if (innerC >= st.xL && innerC < st.xR && st.top[innerC] < st.top[c] && st.top[c] >= 1) out += `M${c} ${st.top[c] - 1}h1v1h-1z`;
      if (outer >= st.xL && outer < st.xR && st.top[outer] > st.top[c]) inn += `M${c} ${st.top[c] + 1}h1v1h-1z`;
    }
    if (inn && o.rimSoftIn) body += `
    <path d="${inn}" fill="${rimFill}" fill-opacity="${o.rimSoftIn}"/>`;
    if (out && o.rimSoft) after += `
  <path d="${out}" fill="${rimFill}" fill-opacity="${o.rimSoft}"/>`;
  } else if (o.bevel) {
    // Tonal edge, vector: the silhouette's back edges stroked inside the silhouette, softened inwards by a blur, so
    // the outside stays crisp against the background while the top face darkens over its last few px.
    const b = o.bevel, wrap = b.wrap ?? 0, m = 12;
    const rimClip = poly([[L[0] + 2, L[1] + wrap], [L[0] - m, L[1] + wrap], [L[0] - m, T[1] - m], [R[0] + m, T[1] - m], [R[0] + m, R[1] + wrap], [R[0] - 2, R[1] + wrap], F]);
    defs += `
  <clipPath id="${id("rc")}"><path d="${rimClip}"/></clipPath>
  <filter id="${id("bb")}" x="-5%" y="-5%" width="110%" height="110%"><feGaussianBlur stdDeviation="${b.blur ?? 1}"/></filter>
  <filter id="${id("be")}" x="-5%" y="-5%" width="110%" height="110%"><feGaussianBlur stdDeviation="${b.edgeBlur ?? 0.4}"/></filter>`;
    body += `
    <g clip-path="url(#${id("rc")})">
      <path d="${sil}" fill="none" stroke="${C.bevelInner}" stroke-opacity="${b.innerOp ?? 0.8}" stroke-width="${f(b.inner * 2)}" filter="url(#${id("bb")})"/>${b.mid ? `
      <path d="${sil}" fill="none" stroke="url(#${id("bv")})" stroke-opacity="${b.midOp ?? 0.5}" stroke-width="${f(b.mid * 2)}" filter="url(#${id("bb")})"/>` : ""}
      <path d="${sil}" fill="none" stroke="url(#${id("bv")})" stroke-opacity="${b.edgeOp ?? 1}" stroke-width="${f(b.edge * 2)}" filter="url(#${id("be")})"/>
    </g>`;
  } else if (o.rim) {
    // Anti-aliased rim along the far edges, wrapping a little way down the side corners.
    const wrap = o.rimWrap ?? 0, m = 12;
    const rimClip = poly([[L[0] + 2, L[1] + wrap], [L[0] - m, L[1] + wrap], [L[0] - m, T[1] - m], [R[0] + m, T[1] - m], [R[0] + m, R[1] + wrap], [R[0] - 2, R[1] + wrap], F]);
    defs += `
  <clipPath id="${id("rc")}"><path d="${rimClip}"/></clipPath>`;
    body += `
    <path d="${sil}" fill="none" stroke="${C.rim}" stroke-opacity="${o.rimOp ?? 1}" stroke-width="${f(o.rim * 2)}" clip-path="url(#${id("rc")})"/>`;
  }
  body += `
  </g>${after}`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${N}" height="${N}" viewBox="0 0 ${N} ${N}">
  <defs>${defs}
  </defs>${body}
</svg>
`;
}

export const SPECS = {
  // 256 and 128: about 89% of the canvas wide (228 and 114 px, was 216 and 108), proportions unchanged (H/w = 1.15),
  // side edges on whole pixels at both sizes (x = 14 and 242 at 256, 7 and 121 at 128), contact shadow inside.
  master: { N: 256, cx: 128, y0: 3, w: 114, t: 57, H: 131, r: [7, 6, 6, 7, 6, 6], hi: 2.5, hiOp: 0.45,
    frontEdge: 1.5, edgeOp: 0.3, edgeFade: 0.5, shadow: "contact", shadowDy: 2.5, shadowBlur: 2.2, shadowOp: 0.32,
    topGlow: 0.5, bevel: { edge: 1.1, edgeBlur: 0.3, mid: 2.4, midOp: 0.5, inner: 3.4, blur: 1.3, innerOp: 1, wrap: 0 } },
  // 64: vector like the master (anti-aliased silhouette), hinted so the side edges sit on whole pixels; the tonal edge
  // starts a little darker at the apex (#7fa3d9) to bridge to the 48 px rim.
  s64: { N: 64, cx: 32, y0: 0, w: 29, t: 14.5, H: 33, r: [1.6, 1.4, 1.5, 1.8, 1.5, 1.4], hi: 1.2, hiOp: 0.45,
    frontEdge: 1, frontEdgeAlign: "left", edgeOp: 0.25, edgeFade: 0.5, shadow: "contact", shadowDy: 0.9, shadowBlur: 0.6, shadowOp: 0.3,
    topGlow: 0.5, pal: { bevelApex: "#6a94d4", bevelCorner: "#a6bfe2" },
    bevel: { edge: 0.9, edgeBlur: 0.2, mid: 1.5, midOp: 0.5, inner: 2.1, blur: 0.45, innerOp: 0.75, wrap: 0 } },
  // 30 to 48: opaque 1 px #5a8fd6 rim on whole pixels plus a partial-alpha #5a8fd6 pixel in every step of the staircase.
  s48: { pix: true, N: 48, cx: 24, y0: 0, w: 22, t: 11, H: 24, r: [0, 0, 1.2, 1.4, 1.2, 0], hi: 1, hiOp: 0.4,
    shadow: "contact", shadowDy: 0.8, shadowBlur: 0.55, shadowOp: 0.3, topGlow: 0.45, rimSoft: 0.4 },
  s40: { pix: true, N: 40, cx: 20, y0: 0, w: 18, t: 9, H: 20, r: [0, 0, 1, 1.2, 1, 0], hi: 1, hiOp: 0.4,
    shadow: "contact", shadowDy: 0.7, shadowBlur: 0.5, shadowOp: 0.25, topGlow: 0.45, rimSoft: 0.4 },
  s36: { pix: true, N: 36, cx: 18, y0: 1, w: 16, t: 8, H: 18, r: [0, 0, 1, 1.2, 1, 0], hi: 1, hiOp: 0.4, topGlow: 0.4, rimSoft: 0.4 },
  s32: { pix: true, N: 32, cx: 16, y0: 1, w: 14, t: 7, H: 16, r: [0, 0, 1, 1.1, 1, 0], hi: 1, hiOp: 0.4, topGlow: 0.4, rimSoft: 0.4 },
  s30: { pix: true, N: 30, cx: 15, y0: 1, w: 13, t: 6.5, H: 15, r: [0, 0, 1, 1, 1, 0], hi: 1, hiOp: 0.4, topGlow: 0.4, rimSoft: 0.4 },
  s24: { pix: true, flatTop: true, N: 24, cx: 12, y0: 0, w: 11, t: 5.5, H: 12, r: [0, 0, 0.8, 0.9, 0.8, 0], hi: 1, hiOp: 0.35 },
  // 20 and 16: pixel cubes 18 x 19 and 14 x 15, centred, a free row under the bottom; the same clean 2:1 staircase and
  // 2 px apex as 24 (22 px wide), so all three read as one cube. Sides 10 and 8 rows under a top of 9 and 7 rows.
  s20: { pixelArt: true, even: true, N: 20, x0: 1, y0: 0, ks: [0, 1, 1, 2, 2, 3, 3, 4, 4], H: 10, hi: 0.2 },
  s16: { pixelArt: true, even: true, N: 16, x0: 1, y0: 0, ks: [0, 1, 1, 2, 2, 3, 3], H: 8, hi: 0.2 },
};

/** Every drawing by file name: master.svg for 128 and 256 px, s16.svg to s64.svg for their own sizes. */
export function iconDrawings() {
  return Object.fromEntries(Object.entries(SPECS).map(([name, spec]) => [`${name}.svg`, cube(spec)]));
}
