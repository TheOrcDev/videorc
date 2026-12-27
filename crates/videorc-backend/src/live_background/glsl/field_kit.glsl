// Shared by Veils, Smoke, Topography and Dot Field:
// `glsl.rs` puts these lines before each of their files, after the version
// line and a `#define STOPS`.
//
// - `u[0]` and `u[1]` as every live background (live_background/mod.rs);
//   `u[0].z` is the second of the loop, already wrapped by `looks::uniforms`.
// - `u[2] = (loop seconds, seed, variant, second variant)`.
// - `u[3..10]`: the design's own constants, listed in its file.
// - `u[10..16]`: the palette's stops, (OKLab colour, place 0 to 1) each.
//
// Lengths are in short sides of the picture, 0 in the middle. Everything is
// drawn in linear light and converted to sRGB once, in `present`.
precision highp float;
precision highp int;

uniform vec4 u[16];
out vec4 outColor;

const float TAU = 6.2831853;
/** One pixel of a 1080-line picture, in short sides. */
const float PX = 1.0 / 1080.0;

float shortSide() { return min(u[0].x, u[0].y); }
/** One render pixel, in short sides. */
float texel() { return 1.0 / shortSide(); }
/** The picture in short sides: (1.78, 1) at 16:9. */
vec2 frame() { return u[0].xy / shortSide(); }
/** The loop's angle: one turn per loop. */
float loopTurn() { return TAU * u[0].z / u[2].x; }

/** Smooth from 0 at `start` to 1 at `stop`, which may be the smaller one. */
float ramp(float value, float start, float stop) {
  float at = clamp((value - start) / (stop - start), 0.0, 1.0);
  return at * at * (3.0 - 2.0 * at);
}

/** 0 where a signed distance is negative, 1 where positive, one pixel wide. */
float edge(float away, float print) {
  return clamp(away / print + 0.5, 0.0, 1.0);
}

/** A line around distance 0; thinner than a pixel, it fades. */
float stripe(float away, float width, float print) {
  float drawn = max(width, print);
  return edge(drawn * 0.5 - abs(away), print) * min(width / drawn, 1.0);
}

/** 1 while a detail of size 1 can be seen, 0 when a pixel swallows it. */
float detailFade(float print) { return ramp(print, 0.75, 0.35); }

/** The last mixing of a hash. */
uint stirred(uint h) {
  h = (h ^ (h >> 15)) * 0x1754dc91u;
  h = (h ^ (h >> 13)) * 0x1411e4b3u;
  return h ^ (h >> 16);
}

uint halvesSwapped(uint h) { return (h << 16) | (h >> 16); }

/** 32 random bits for a pair of whole numbers. */
uint hash(uvec2 p) {
  return stirred((p.x * 0xdf8b268fu) ^ (halvesSwapped(p.y) * 0xd00ddf43u));
}

uint hashCell(vec2 cell, uint seed) {
  return hash(uvec2(ivec2(cell)) + uvec2(seed, halvesSwapped(seed)));
}

/** The look's seed for one purpose. */
uint seedOf(uint channel) { return hash(uvec2(uint(u[2].y), channel)); }

float random1(uint bits) { return float(bits >> 8) / 16777216.0; }
vec2 random2(uint bits) { return vec2(uvec2(bits & 65535u, bits >> 16)) / 65536.0; }
vec3 random3(uint bits) {
  return vec3(uvec3(bits, bits >> 10, bits >> 20) & 1023u) / 1024.0;
}

/** A cell corner's slope: a random one that turns, half of them each way. */
vec2 cornerSlope(uint bits, vec2 spin) {
  float across = (bits & 1u) == 0u ? spin.y : -spin.y;
  vec2 lean = random2(bits) * 2.0 - 1.0;
  return lean * spin.x + vec2(lean.y, -lean.x) * across;
}

/** The slopes at a cell's four corners: a and b below, c and d above. */
struct Corners {
  vec2 a;
  vec2 b;
  vec2 c;
  vec2 d;
};

/** Each corner's bits are its `hashCell`, with the work the four share done once. */
Corners cornersOf(vec2 cell, uint seed, vec2 spin) {
  uvec2 at = uvec2(ivec2(cell)) + uvec2(seed, halvesSwapped(seed));
  uint left = at.x * 0xdf8b268fu;
  uint right = left + 0xdf8b268fu;
  uint low = halvesSwapped(at.y) * 0xd00ddf43u;
  uint high = halvesSwapped(at.y + 1u) * 0xd00ddf43u;
  Corners corners;
  corners.a = cornerSlope(stirred(left ^ low), spin);
  corners.b = cornerSlope(stirred(right ^ low), spin);
  corners.c = cornerSlope(stirred(left ^ high), spin);
  corners.d = cornerSlope(stirred(right ^ high), spin);
  return corners;
}

/** Gradient noise, mostly within 0.5 of 0. `spin` is (cos, sin) of a turn. */
float noise1(vec2 p, uint seed, vec2 spin) {
  vec2 cell = floor(p);
  vec2 f = p - cell;
  vec2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  Corners corners = cornersOf(cell, seed, spin);
  float a = dot(corners.a, f);
  float b = dot(corners.b, f - vec2(1.0, 0.0));
  float c = dot(corners.c, f - vec2(0.0, 1.0));
  float d = dot(corners.d, f - vec2(1.0, 1.0));
  return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

/** One noise in x and its exact slope in yz. */
vec3 noiseSlope(vec2 p, uint seed, vec2 spin) {
  vec2 cell = floor(p);
  vec2 f = p - cell;
  vec2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  // How fast `w` itself changes.
  vec2 ease = f * (1.0 - f);
  ease = 30.0 * ease * ease;
  Corners corners = cornersOf(cell, seed, spin);
  float a = dot(corners.a, f);
  float b = dot(corners.b, f - vec2(1.0, 0.0));
  float c = dot(corners.c, f - vec2(0.0, 1.0));
  float d = dot(corners.d, f - vec2(1.0, 1.0));
  float below = mix(a, b, w.x);
  float above = mix(c, d, w.x);
  // The product rule: the corners' slopes mixed as their heights are, and the
  // heights as far as the mixing moves.
  vec2 slope = mix(mix(corners.a, corners.b, w.x), mix(corners.c, corners.d, w.x), w.y);
  slope += ease * vec2(mix(b - a, d - c, w.y), above - below);
  return vec3(mix(below, above, w.y), slope);
}

/** OKLab (Bjorn Ottosson, https://bottosson.github.io/posts/oklab/) to linear light. */
vec3 fromOklab(vec3 lab) {
  vec3 cones = vec3(
    lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
    lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
    lab.x - 0.0894841775 * lab.y - 1.291485548 * lab.z);
  cones = cones * cones * cones;
  return max(vec3(
    4.0767416621 * cones.x - 3.3077115913 * cones.y + 0.2309699292 * cones.z,
    -1.2684380046 * cones.x + 2.6097574011 * cones.y - 0.3413193965 * cones.z,
    -0.0041960863 * cones.x - 0.7034186147 * cones.y + 1.707614701 * cones.z), vec3(0.0));
}

/** The look's palette at 0 to 1, in linear light. */
vec3 palette(float at) {
  vec4 last = u[10];
  vec3 lab = last.xyz;
  for (int i = 1; i < STOPS; i++) {
    vec4 next = u[10 + i];
    lab = mix(lab, next.xyz, clamp((at - last.w) / max(next.w - last.w, 1e-4), 0.0, 1.0));
    last = next;
  }
  return fromOklab(lab);
}

/** The palette at 0 and at 1, without the search. */
vec3 paletteStart() { return fromOklab(u[10].xyz); }
vec3 paletteEnd() { return fromOklab(u[9 + STOPS].xyz); }

/** A soft grain that stands still, as large at any size. `p` in short sides. */
vec3 fineGrain(vec3 light, vec2 p, float amount, uint seed) {
  float fade = detailFade(0.5 * texel() / PX);
  if (fade <= 0.0) return light;
  vec2 g = p / PX + 4096.0;
  vec2 still = vec2(1.0, 0.0);
  float grain = noise1(vec2(0.8 * g.x - 0.6 * g.y, 0.6 * g.x + 0.8 * g.y) * 0.61, seed, still)
    + 0.7 * noise1(vec2(0.6 * g.x - 0.8 * g.y, 0.8 * g.x + 0.6 * g.y) * 0.29, seed + 1u, still);
  vec3 seen = max(pow(max(light, vec3(0.0)), vec3(1.0 / 3.0))
    + 0.11 * amount * grain * fade, vec3(0.0));
  return seen * seen * seen;
}

/** Linear light to sRGB, with a dither that stands still, then Dim. */
void present(vec3 light) {
  light = max(light, vec3(0.0));
  light /= max(1.0, max(light.r, max(light.g, light.b)));
  vec3 shown = mix(light * 12.92, 1.055 * pow(light, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, light));
  uvec2 p = uvec2(gl_FragCoord.xy);
  shown += (random1(hash(p)) - random1(hash(p + 8191u))) / 255.0;
  outColor = vec4(clamp(shown, 0.0, 1.0) * (1.0 - u[1].z), 1.0);
}
