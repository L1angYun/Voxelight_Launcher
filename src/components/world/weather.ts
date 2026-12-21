// SPDX-License-Identifier: GPL-3.0-only
import { MOTION } from "../../design/motion";
import type { WorldWeather } from "./types";

/** Use the renderer's clock so weather sleeps with the world, including GPU backpressure. */
export class Weather {
  cloud = 0;
  rain = 0;
  snow = 0;
  time = 0;

  step(mode: WorldWeather, seconds: number, animated: boolean) {
    if (!animated) {
      this.cloud = this.rain = this.snow = 0;
      return;
    }
    const dt = Math.max(0, Math.min(.05, seconds));
    const blend = 1 - Math.exp(-dt * 3 / MOTION.duration.ambient);
    const fade = (from: number, to: boolean) => {
      const target = Number(to);
      const next = from + (target - from) * blend;
      return Math.abs(next - target) < .008 ? target : next;
    };
    this.cloud = fade(this.cloud, mode !== "clear");
    this.rain = fade(this.rain, mode === "rain");
    this.snow = fade(this.snow, mode === "snow");
    if (this.cloud > 0) this.time += dt;
  }
}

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
uniform float uSpan, uN, uTime, uSnow, uGain, uLight, uLat;
uniform vec3 uEye, uPoint, uAccent, uInk;
out vec4 vColour;
out vec3 vLocal;
out float vFrost;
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
  vec3 local = aPos;
  float y = h;
  if (part == 0 && t < impact) {
    float remaining = 1.-t/impact;
    y += 39.*remaining;
    if (snow) {
      float swirl = uTime * 1.7 + id;
      float angle = id + uTime * (1. + speed);
      local.xy = mat2(cos(angle),sin(angle),-sin(angle),cos(angle)) * local.xy;
      local *= .18*size;
      xz += vec2(2.3*sin(swirl*.62)-7., 1.3*cos(swirl)) * smoothstep(0.,.35,remaining);
      fade *= smoothstep(0.,.05,remaining);
    } else {
      xz.x -= 4.6*remaining;
      local *= vec3(.062,.84,.062)*size;
      local.x -= local.y*.118;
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
  // Leave a quiet area over the dock, the title and the top bar.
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
  vColour = vec4(facet, fade*uGain*mix(.88,.72,uLight*(1.-uSnow)));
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
