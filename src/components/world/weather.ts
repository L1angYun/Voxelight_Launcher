// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import type { WorldWeather } from "./types";

/** What each weather is made of. Cloud goes with every one but clear. */
interface Sky { rain?: 1; snow?: 1; heavy?: number; grey?: number; mist?: number; wind?: number; thunder?: 1 }
const SKIES: Record<WorldWeather, Sky> = {
  clear: {},
  clouds: {},
  overcast: { grey: 1 },
  fog: { grey: .45, mist: 1 },
  rain: { rain: 1 },
  downpour: { rain: 1, heavy: 1, grey: .8, mist: .25, wind: .3 },
  storm: { rain: 1, heavy: .7, grey: 1, wind: .5, thunder: 1 },
  sleet: { rain: 1, snow: 1, grey: .4 },
  snow: { snow: 1 },
  blizzard: { snow: 1, heavy: 1, grey: .7, mist: .5, wind: 1 },
};

const unit = (n: number) => { const x = Math.sin(n * 91.345) * 4758.5453; return x - Math.floor(x); };

/** Two soft swells and a long afterglow, and then seconds of rest. */
function glow(age: number) {
  const swell = (t: number) => t <= 0 ? 0 : t < .09 ? (t / .09) ** 2 * (3 - 2 * t / .09) : Math.exp(-(t - .09) / .2);
  return Math.max(swell(age), .55 * swell(age - .3));
}

/** Keep the fronts independent. Reversing a switch retraces its current
 * position, even halfway through turning rain into snow. */
export class Weather {
  cloud = 0;
  fall = 0;
  frost = 0;
  sleet = 0;
  heavy = 0;
  grey = 0;
  mist = 0;
  wind = 0;
  thunder = 0;
  time = 0;
  drift = 0;
  /** Counts the strikes; each has a place and a shape of its own. */
  strike = 0;
  private strikeAge = Infinity;
  private rest = 2;

  // Sleet makes up what the turn from rain to snow has not brought yet, so neither thins out on the way.
  get rain() { return this.fall * Math.min(1, 1 - this.frost + this.sleet); }
  get snow() { return this.fall * Math.min(1, this.frost + this.sleet); }
  get flash() { return this.strikeAge > 4 ? 0 : this.thunder * glow(this.strikeAge); }

  step(mode: WorldWeather, seconds: number, animated: boolean, breeze = 0) {
    if (!animated) {
      this.cloud = this.fall = this.frost = this.sleet = this.heavy = this.grey = this.mist = this.wind = this.thunder = 0;
      this.strikeAge = Infinity;
      return;
    }
    // A settings file edited by hand can name anything.
    const sky = SKIES[mode] ?? SKIES.clouds;
    const dt = Math.max(0, Math.min(.05, seconds));
    const step = dt / (2 * MOTION.duration.ambient);
    const advance = (from: number, to: number) => from < to ? Math.min(to, from + step) : Math.max(to, from - step);
    const wet = Boolean(sky.rain || sky.snow);
    const both = Number(Boolean(sky.rain && sky.snow));
    // Set the first drop's kind before it becomes visible. When drying
    // out, keep the mix until the last particles have left the screen.
    if (!this.fall) {
      this.frost = Number(Boolean(sky.snow && !sky.rain));
      this.sleet = both;
      this.heavy = sky.heavy ?? 0;
    } else if (wet) {
      // Sleet only adds what is missing: the kind that already falls stays. Once
      // both fall in full, a turn that was cut short ends out of sight.
      if (!both) this.frost = advance(this.frost, sky.snow ?? 0);
      else if (this.sleet === 1) this.frost = advance(this.frost, Math.round(this.frost));
      this.sleet = advance(this.sleet, both);
      this.heavy = advance(this.heavy, sky.heavy ?? 0);
    }
    this.cloud = advance(this.cloud, Number(mode !== "clear"));
    this.fall = advance(this.fall, Number(wet));
    this.grey = advance(this.grey, sky.grey ?? 0);
    this.mist = advance(this.mist, sky.mist ?? 0);
    this.wind = advance(this.wind, mode === "clear" ? 0 : Math.max(sky.wind ?? 0, Math.min(1, Math.max(0, breeze))));
    this.thunder = advance(this.thunder, sky.thunder ?? 0);
    if (this.cloud > 0) {
      // A cloudburst falls faster, and so do flakes in a blizzard.
      this.time += dt * (1 + this.heavy * (.25 + .75 * this.frost));
      // The wind picks up between endpoints. Never accelerate falling
      // particles or change their impact times to speed up the clouds.
      const gust = (t: number) => t * (1 - t);
      this.drift += dt * (1 + 1.4 * this.wind + 36 * Math.max(gust(this.cloud), gust(this.fall), this.fall * gust(this.frost)));
    }
    this.strikeAge += dt;
    if (this.thunder > .9 && (this.rest -= dt) <= 0) {
      this.strike++;
      this.strikeAge = 0;
      this.rest = 4.5 + 8 * unit(this.strike);
    }
  }
}

// Sky, projected slopes and precipitation all sample the same slanted
// front. The sky leads the ground, and both endpoints are exact.
export const WEATHER_FRONT = `
float weatherFront(float progress, vec2 uv) {
  float x = dot(clamp(uv, 0., 1.), vec2(.8, -.2)) + .2;
  return smoothstep(.63*x, .63*x + .37, progress);
}`;

// Fog fills the valleys and leaves the ridges standing in it, further off
// first. The banks roll through on the cloud clock.
export const WEATHER_MIST = `
uniform float uMist, uMistClock;
float valleyMist(vec3 at, float away) {
  float roll = sin(at.x*.061 + uMistClock*.17 + 1.7*sin(at.z*.047)) + .6*sin(at.z*.083 - uMistClock*.11 + at.x*.021);
  float top = 9. + 3.4*roll;
  return uMist * (1. - smoothstep(top - 6., top + 5., at.y)) * smoothstep(16., 74., away);
}`;

// Reuse the scene's cube mesh and depth buffer. A drop and its two splash
// fragments share a landing cell. Keep the impact on that same terrace even
// as the field ripples under the pointer. Snow settles without a splash.
export const WEATHER_VERTEX = `#version 300 es
precision highp float;
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNor;
uniform mat4 uVP;
uniform sampler2D uField;
uniform vec2 uOffset;
uniform float uSpan, uN, uTime, uSnow, uFall, uFrost, uSleet, uHeavy, uWind, uCount, uLight, uLat;
uniform vec3 uEye, uPoint, uAccent, uInk;
out vec4 vColour;
out vec3 vLocal;
out float vFrost;
${WEATHER_FRONT}
float seed(float n) {
  vec3 p = fract(vec3(n) * vec3(.1031,.1030,.0973));
  p += dot(p,p.yzx+33.33);
  return fract((p.x+p.y)*p.z);
}
void main() {
  bool snow = uSnow > .5;
  vLocal = aPos;
  vFrost = uSnow * uLight;
  float id = float(snow ? gl_InstanceID : gl_InstanceID / 3) + 1.;
  int part = snow ? 0 : gl_InstanceID % 3;
  float speed = seed(id+38.);
  float life = mix(1.25, 1.76, speed) * (snow ? 5.6 : 1.);
  float cycle = uTime / life + seed(id+13.);
  float t = fract(cycle);
  float impact = snow ? .98 : .86;
  float random = id + 17. * floor(cycle);
  float side = seed(random+16.);
  vec2 xz = vec2((seed(random)-.5)*106., 28.-93.*side);
  vec2 grid = ((xz-uOffset)/uSpan+.5)*uN;
  vec4 ground = texelFetch(uField, ivec2(grid), 0);
  float h = (ground.r*65280.+ground.g*255.) * (40./65535.);
  float distanceToEye = distance(uEye, vec3(xz.x,h,xz.y));
  float size = mix(.55,1.3,seed(id+19.)) * mix(1.,.78,uLat);
  float fade = smoothstep(0.,.1,t) * (1.-smoothstep(65.,110.,distanceToEye));
  // The drops past the usual count belong to a cloudburst alone.
  if (id > uCount) fade *= smoothstep(seed(id+71.)*.7, seed(id+71.)*.7+.3, uHeavy);
  // Wind leans the whole fall over; every drop still lands on its own cell.
  float lean = .118 + .30*uWind;
  vec3 local = aPos;
  float y = h;
  float near = distanceToEye;
  if (part == 0 && t < impact) {
    float remaining = 1.-t/impact;
    y += 39.*remaining;
    if (snow) {
      float swirl = uTime * 1.7 + id;
      float angle = id + uTime * (1. + speed);
      local.xy = mat2(cos(angle),sin(angle),-sin(angle),cos(angle)) * local.xy;
      local *= .18*size*(1.+.2*uHeavy);
      xz += vec2(2.3*sin(swirl*.62)-7., 1.3*cos(swirl)) * smoothstep(0.,.35,remaining);
      xz.x -= 46.*uWind*remaining;
      fade *= smoothstep(0.,.05,remaining);
    } else {
      xz.x -= 39.*lean*remaining;
      // A drop close to the camera is a thin streak too, not a bar. Where it hangs
      // counts, not where it lands: one that lands far off can still pass right by.
      near = distance(uEye, vec3(xz.x,y,xz.y));
      float slim = min(1., near / 34.);
      local *= vec3(.05*slim,.84*mix(.34,1.,slim)*(1.+.55*uHeavy),.05*slim)*size;
      local.x += local.y*-lean;
    }
  } else if (part != 0 && t >= impact) {
    float s = (t-impact)/(1.-impact);
    float direction = part == 1 ? 1. : -1.;
    local *= .15*size*(1.-s*.7);
    xz += vec2(direction*.66,.26)*s;
    y += .05+1.55*s*(1.-s);
    fade *= 1.-s;
  } else {
    gl_Position = vec4(2.,2.,2.,1.);
    vColour = vec4(0.);
    return;
  }
  vec4 center = uVP*vec4(xz.x,y,xz.y,1.);
  vec2 screen = center.xy / max(.01,center.w);
  vec2 uv = screen*.5+.5;
  float ice = weatherFront(uFrost, uv);
  // The front of the sleet runs against that of the frost, so the two always add up.
  fade *= weatherFront(uFall, uv) * min(1., (snow ? ice : 1.-ice) + 1.-weatherFront(1.-uSleet, uv));
  // Leave a quiet area over the dock, the title and the top bar.
  if (!snow) fade *= smoothstep(9., 24., near);
  fade *= max(smoothstep(-.47,-.1,screen.x),smoothstep(.13,.55,screen.y));
  fade *= 1.-smoothstep(.70,.88,screen.y);
  vec3 frost = mix(uPoint, uInk, uLight);
  vec3 colour = snow ? mix(frost, uAccent, .06) : mix(uPoint, uAccent, .48);
  float shade = .9+.17*dot(aNor,vec3(.6,.75,.27));
  vec3 facet = colour * shade;
  if (snow && uLight > .5) {
    // The light theme has a paper sky. Give ice a glint and a shaded
    // side so its silhouette survives both the sky and the shaded slopes.
    vec3 ice = mix(uInk, uAccent, .32);
    facet = mix(ice, vec3(1.), smoothstep(-.4, .48, aNor.y + aNor.z*.42));
  }
  vColour = vec4(facet, fade*mix(.88,.72,uLight*(1.-uSnow)));
  gl_Position = uVP * vec4(vec3(xz.x,y,xz.y)+local,1.);
}`;

export const WEATHER_FRAGMENT = `#version 300 es
precision highp float;
in vec4 vColour;
in vec3 vLocal;
in float vFrost;
out vec4 o;
void main() {
  vec3 p = abs(vLocal);
  float rim = max(min(p.x,p.y),min(max(p.x,p.y),p.z));
  float edge = smoothstep(.28,.5,rim);
  o = vec4(vColour.rgb * (1.-.31*vFrost*edge), vColour.a);
}`;
