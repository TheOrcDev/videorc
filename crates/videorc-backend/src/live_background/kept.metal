// Canyon, Cloudbank and Frost (`steps.rs`), after `looped.metal` in one library.
// Same drawing and order as the GLSL; each name carries its design's, and `u`
// and the pictures a pass reads are arguments here.

namespace looped {

/** A place in a picture that another pass drew: those lie top-down here. */
inline float2 topUv(float2 uv) { return float2(uv.x, 1.0 - uv.y); }

// ---------------------------------------------------------------- Canyon
// Canyon: a walk through a narrow slot of sandstone, with the sun on the far wall.
//
// - `u[3] = (where the way leads, across and up, 0 to 1; how far it is until
//   the walk repeats; haze)`.
// - Palette: 0 the sand, 0.35 the stone, 0.7 the sky, 1 the sun.
//
// The water cut a way that swings from side to side, more or less at each
// height, so both walls are a middle and a width for each height and depth.
// That never changes, and neither does the light: it is worked out once.
// `First` and twice `Bounce` follow the light from
// wall to wall in a small map, and `Walls` keeps all that a frame
// reads in three stripes, one above the other: the middle, the width and the
// sun on both walls; the light on the left wall; and that on the right one.
// `Shape` finds the walls roughly each frame, so that the last
// pass starts its steps right in front of them.

constant float CANYON_HIGH = 4.0;

constant float3 CANYON_SUN = float3(-0.5, 1.0, 0.3);
constant float2 CANYON_STRIPE = float2(512.0, 256.0);

inline float canyonBay(constant float4* u) { return u[3].z; }

/** The middle of the way at a height and depth. */
inline float canyonMiddle(float y, float z, constant float4* u) {
  float a = TAU * z / canyonBay(u) + 2.83;
  return min(0.25 * canyonBay(u), 1.0)
    * (0.62 * sin(a + 0.5 * y) + 0.3 * sin(2.0 * a - 1.1 * y + 1.0) + 0.13 * sin(3.0 * a + 2.3 * y + 0.7 * sin(1.7 * y + a)));
}

inline float canyonWidth(float y, float z, constant float4* u) {
  float a = TAU * z / canyonBay(u) + 2.83;
  return 0.6 - 0.07 * y + 0.17 * sin(2.0 * a + 1.9 * y + 2.0) + 0.1 * sin(3.0 * a - 3.3 * y) + 0.05 * sin(5.0 * a + 5.7 * y);
}

/** How deep a place is in the stone; less than 0 between the walls. */
inline float canyonInStone(float3 p, constant float4* u) { return abs(p.x - canyonMiddle(p.y, p.z, u)) - canyonWidth(p.y, p.z, u); }

inline float3 canyonSkyLight(constant float4* u) { return 5.0 * palette(0.7, 4, u); }

/** How much of the sun gets to a place. */
inline float canyonSunAt(float3 p, constant float4* u) {
  float open = 1.0;
  for (int i = 1; i < 24; i++) {
    float up = (CANYON_HIGH - p.y) * pow(float(i) / 24.0, 1.5);
    open = min(open, 0.5 - canyonInStone(p + up * CANYON_SUN, u) / (0.12 * up + 0.02));
  }
  return clamp(open, 0.0, 1.0);
}

constant int CANYON_RAYS = 220;

/** The way out of the wall that a ray meets, and how far that is. No way out: the open sky. */
inline float4 canyonMeet(float3 o, float3 d, constant float4* u) {
  float t = 0.004;
  float before = t;
  float last = d.y < 0.0 ? -o.y / d.y : (CANYON_HIGH - o.y) / max(d.y, 1e-4);
  float back = 0.0;
  for (int i = 0; i < 70; i++) {
    float deep = canyonInStone(o + d * t, u);
    if (back > 0.0) {
      back *= 0.5;
      if (back < 1e-3 * (1.0 + t)) break;
      if (deep > 0.0) {
        t -= back;
      } else {
        before = t;
        t += back;
      }
    } else if (deep > 0.0) {
      back = 0.5 * (t - before);
      t -= back;
    } else if (t >= last) {
      return float4(0.0, d.y < 0.0 ? 1.0 : 0.0, 0.0, last);
    } else {
      before = t;
      t = min(t + max(-0.5 * deep, 0.01 * (1.0 + t)), last);
    }
  }
  float3 p = o + d * before;
  float2 e = float2(0.004, 0.0);
  float3 n = -float3(canyonInStone(p + e.xyy, u) - canyonInStone(p - e.xyy, u), canyonInStone(p + e.yxy, u) - canyonInStone(p - e.yxy, u),
    canyonInStone(p + e.yyx, u) - canyonInStone(p - e.yyx, u));
  return float4(normalize(n), before);
}

/** The place on the wall that a texel of the map stands for, and which way it looks. */
inline void canyonPlaceOf(float2 frag, thread float3& p, thread float3& n, constant float4* u) {
  float2 uv = frag / u[0].xy;
  float y = max(fract(2.0 * uv.x), 0.02) * CANYON_HIGH;
  float z = uv.y * canyonBay(u);
  float3 d = float3(uv.x < 0.5 ? -1.0 : 1.0, 0.0, 0.0);
  p = float3(canyonMiddle(y, z, u), y, z);
  float4 hit = canyonMeet(p, d, u);
  n = dot(hit.xyz, hit.xyz) == 0.0 ? -d : hit.xyz;
  p += d * hit.w + n * 0.004;
}

/** Ray `i` of all that leave a wall, turned by `own`. */
inline float3 canyonRay(int i, float3 n, float own) {
  float3 a = normalize(cross(n, float3(0.31, 0.2, 0.93)));
  float3 b = cross(n, a);
  float r = (float(i) + 0.5) / float(CANYON_RAYS);
  float turned = float(i) * 2.399963 + own;
  return n * sqrt(1.0 - r) + sqrt(r) * (a * cos(turned) + b * sin(turned));
}

/** The light straight from the sky, and in w how much of the sun. */
inline float4 canyonPassFirst(float2 frag, constant float4* u) {
  float3 p;
  float3 n;
  canyonPlaceOf(frag, p, n, u);
  float own = TAU * random1(hash(uint2(frag)));
  float sum = 0.0;
  for (int i = 0; i < CANYON_RAYS; i++) {
    float4 hit = canyonMeet(p, canyonRay(i, n, own), u);
    if (dot(hit.xyz, hit.xyz) == 0.0) sum += 1.0;
  }
  return float4(sum / float(CANYON_RAYS) * canyonSkyLight(u), canyonSunAt(p, u));
}

/** What a wall or the sand at `q` sends on: the light it got, and the sun. */
inline float3 canyonSentOn(float3 q, float3 n, texture2d<float> t0, sampler smp, constant float4* u) {
  float4 light = t0.sample(smp, topUv(float2(clamp(q.y / CANYON_HIGH, 0.02, 0.98) * 0.5 + (q.x < canyonMiddle(q.y, q.z, u) ? 0.0 : 0.5), fract(q.z / canyonBay(u)))), level(0.0));
  float3 ground = n.y > 0.9 && q.y < 0.01 ? paletteStart(u) : palette(0.35, 4, u);
  return ground * (light.rgb + 16.0 * paletteEnd(4, u) * max(dot(n, normalize(CANYON_SUN)), 0.0) * light.w);
}

/** The light from the sky and from the walls around. */
inline float4 canyonPassBounce(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float3 p;
  float3 n;
  canyonPlaceOf(frag, p, n, u);
  float own = TAU * random1(hash(uint2(frag)));
  float3 sum = float3(0.0);
  for (int i = 0; i < CANYON_RAYS; i++) {
    float3 d = canyonRay(i, n, own);
    float4 hit = canyonMeet(p, d, u);
    if (dot(hit.xyz, hit.xyz) == 0.0) {
      sum += canyonSkyLight(u);
    } else {
      sum += canyonSentOn(p + d * hit.w, hit.xyz, t0, smp, u);
    }
  }
  return float4(sum / float(CANYON_RAYS), canyonSunAt(p, u));
}

/** The light on a wall, a little softened. `side`: 0 left, 1 right. */
inline float3 canyonSoftLight(float side, float y, float z, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 off = 0.8 / u[4].xy;
  float3 sum = float3(0.0);
  for (int i = 0; i < 4; i++) {
    float2 at = float2(clamp(y / CANYON_HIGH, 0.02, 0.98) * 0.5, z) + off * (float2(float(i & 1), float(i >> 1)) * 2.0 - 1.0);
    sum += 0.25 * t0.sample(smp, topUv(float2(clamp(at.x, 0.5 / u[4].x, 0.5 - 0.5 / u[4].x) + 0.5 * side, fract(at.y))), level(0.0)).rgb;
  }
  return sum;
}

inline float4 canyonPassWalls(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 at = floor(frag);
  float stripe = floor(at.y / CANYON_STRIPE.y);
  float z = at.x / (CANYON_STRIPE.x - 1.0);
  float y = (at.y - stripe * CANYON_STRIPE.y) / (CANYON_STRIPE.y - 1.0) * CANYON_HIGH;
  if (stripe > 0.5) {
    return float4(canyonSoftLight(stripe - 1.0, y, z, t0, smp, u), 1.0);
  }
  float wide = canyonWidth(y, z * canyonBay(u), u);
  float center = canyonMiddle(y, z * canyonBay(u), u);
  return float4(center, wide, canyonSunAt(float3(center - wide + 0.004, y, z * canyonBay(u)), u), canyonSunAt(float3(center + wide - 0.004, y, z * canyonBay(u)), u));
}

inline float4 canyonFromMap(float which, float y, float z, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 at = float2(fract(z / canyonBay(u)), clamp(y / CANYON_HIGH, 0.0, 1.0)) * (CANYON_STRIPE - 1.0) + 0.5;
  return t0.sample(smp, topUv((at + float2(0.0, which * CANYON_STRIPE.y)) / (CANYON_STRIPE * float2(1.0, 3.0))), level(0.0));
}

/** As `inStone`, out of the map. */
inline float canyonDeepAt(float3 p, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 wall = canyonFromMap(0.0, p.y, p.z, t0, smp, u).xy;
  return abs(p.x - wall.x) - wall.y;
}

inline float canyonLens(constant float4* u) { return mix(0.55, 0.8, ramp(frame(u).y, 1.0, 1.6)); }

inline void canyonLook(float2 uv, thread float3& eye, thread float3& aim, constant float4* u) {
  float walked = u[0].z / u[2].x * canyonBay(u);
  eye = float3(canyonMiddle(1.1, walked, u), 1.1, walked);
  aim = float3((uv - u[3].xy) * frame(u) / canyonLens(u), 1.0);
  aim.x += (canyonMiddle(1.1, walked + 2.5, u) - eye.x) / 2.5;
}

/** How near the walls are: 1 / the distance, a little too near. */
inline float4 canyonPassShape(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float3 eye;
  float3 aim;
  canyonLook(frag / u[0].xy, eye, aim, u);
  float t = 0.004;
  float last = aim.y < 0.0 ? -eye.y / aim.y : (CANYON_HIGH - eye.y) / max(aim.y, 1e-4);
  float before = t;
  for (int i = 0; i < 60; i++) {
    float deep = canyonDeepAt(eye + aim * t, t0, smp, u);
    if (deep > 0.0 || t >= last) break;
    before = t;
    t = min(t + max(-0.5 * deep, 0.012 * (1.0 + t)), last);
  }
  return float4(1.0 / max(before, 0.01), 0.0, 0.0, 1.0);
}

constant int CANYON_STEPS = 56;

/** Two noises of several sizes on a wall that repeats. `q.x` counts bays, `many` cells in each unit. */
inline float2 canyonCloud(float2 q, float2 many, int sizes, float gain, uint seed, float2 print, constant float4* u) {
  float2 sum = float2(0.0);
  float weight = 1.0;
  float all = 0.0;
  for (int i = 0; i < sizes; i++) {
    float seen = detailFade(max(print.x * many.x / canyonBay(u), print.y * many.y));
    if (seen > 0.0) {
      float2 p = q * many;
      float2 cell = floor(p);
      float2 f = p - cell;
      float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
      float2 part = float2(0.0);
      for (int k = 0; k < 4; k++) {
        float2 c = float2(float(k & 1), float(k >> 1));
        float2 m = mix(1.0 - w, w, c);
        uint bits = hashCell(float2(gl_mod(cell.x + c.x, many.x), cell.y + c.y), seed);
        part += m.x * m.y * float2(dot(random2(bits) * 2.0 - 1.0, f - c), dot(random2(hash(uint2(bits, 7u))) * 2.0 - 1.0, f - c));
      }
      sum += weight * seen * part;
    }
    all += weight;
    weight *= gain;
    many *= 2.0;
    seed += 7919u;
  }
  return sum / all;
}

/** What the eye gets from a wall or the sand at `p`, `far` along `d`. */
inline float3 canyonSeen(float3 p, float3 d, float far, texture2d<float> t0, sampler smp, constant float4* u) {
  float loop = TAU * (p.z - far) / canyonBay(u);
  float4 wall = canyonFromMap(0.0, p.y, p.z, t0, smp, u);
  float aside = p.x - wall.x;
  bool sand = p.y < 0.004;
  float2 e = float2(canyonBay(u) / CANYON_STRIPE.x, CANYON_HIGH / CANYON_STRIPE.y);
  float3 n = float3(0.0, 1.0, 0.0);
  if (!sand) {
    float2 up = canyonFromMap(0.0, p.y + e.y, p.z, t0, smp, u).xy - canyonFromMap(0.0, p.y - e.y, p.z, t0, smp, u).xy;
    float2 on = canyonFromMap(0.0, p.y, p.z + e.x, t0, smp, u).xy - canyonFromMap(0.0, p.y, p.z - e.x, t0, smp, u).xy;
    float side = aside < 0.0 ? -1.0 : 1.0;
    n = normalize(float3(-side, (side * up.x + up.y) / (2.0 * e.y), (side * on.x + on.y) / (2.0 * e.x)));
  }
  float3 way = normalize(d);
  float size = far * texel(u) / canyonLens(u);
  // The lens looks at what is some way off: the wall beside it is a little out of focus.
  float2 print = float2(size / max(abs(dot(way, n)), 0.02), size) + 0.0025 * max(1.0 - 0.4 * far, 0.0);
  // The sand has the light of both walls.
  float right = sand ? ramp(aside, -0.6, 0.6) : step(0.0, aside);
  float3 light = float3(0.0);
  if (right < 1.0) light += (1.0 - right) * canyonFromMap(1.0, p.y, p.z, t0, smp, u).rgb;
  if (right > 0.0) light += right * canyonFromMap(2.0, p.y, p.z, t0, smp, u).rgb;
  float open = sand ? canyonSunAt(p, u) : aside < 0.0 ? wall.z : wall.w;
  float2 q = float2(p.z / canyonBay(u), sand ? p.x : p.y);
  float focus = ramp(cos(loop - 0.4), 0.9, 0.2);
  if (sand) {
    float2 drift = canyonCloud(q, float2(28.0, 5.0), 4, 0.85, seedOf(1u, u), print, u);
    float2 grit = canyonCloud(q, float2(294.0, 95.0), 2, 0.9, seedOf(4u, u), print, u);
    float3 sun = 16.0 * paletteEnd(4, u) * max(dot(normalize(float3(0.5 * drift.x, 1.0, 0.5 * drift.y)), normalize(CANYON_SUN)), 0.0) * open;
    return paletteStart(u) * (1.0 + 0.7 * drift.x + 0.95 * focus * grit.y) * (3.0 * light + sun);
  }
  float3 sun = 16.0 * paletteEnd(4, u) * max(dot(n, normalize(CANYON_SUN)), 0.0) * open;
  float2 drift = canyonCloud(q, float2(4.0, 1.3), 4, 0.6, seedOf(1u, u), print, u);
  float2 grit = canyonCloud(q, float2(300.0, 44.0), 3, 0.9, seedOf(4u, u), print, u);
  float a = TAU * p.z / canyonBay(u);
  // Sand that the wind laid in beds: each has its thickness, its tilt and how hard it is.
  float bed = 2.6 * (p.y + 0.16 * sin(4.3 * p.y) + 0.1 * p.x + 0.12 * sin(a + 1.0) + 0.14 * drift.x);
  float cell = floor(bed);
  float in_ = bed - cell;
  float3 own = random3(hashCell(float2(cell, 0.0), seedOf(2u, u)));
  float thin = (in_ + (own.x - 0.5) * 1.4 * sin(a + 6.28 * own.y)) * mix(7.0, 22.0, own.z);
  float leaf = floor(thin);
  float at = thin - leaf;
  float3 one = random3(hashCell(float2(leaf, cell), seedOf(3u, u)));
  // In the narrow bend the nearest layers blend together.
  float relief = 1.0 - 0.86 * ramp(-sin(loop), 0.0, 0.65) * ramp(far, 2.3, 0.4);
  float worn = ramp(drift.y, -0.22, 0.26);
  float fine = detailFade(print.y * 2.6 * mix(7.0, 22.0, own.z)) * (0.15 + worn) * relief;
  // A hard one stands out: light on its upper edge and shade under it.
  float ledge = fine * (one.x - 0.5) * (exp(-9.0 * at) - exp(-9.0 * (1.0 - at)))
    + 1.2 * relief * (0.3 + worn) * (own.z - 0.5) * (exp(-16.0 * in_) - exp(-16.0 * (1.0 - in_)));
  light += sun * (1.0 + 0.7 * ledge);
  float3 stone = palette(0.35, 4, u) * (mix(1.0, 0.86 + 0.28 * own.y, relief) + 0.22 * fine * (one.y - 0.5) + 0.3 * grit.x) * (1.0 + 0.4 * ledge);
  // The near wall is in the shade and only has the blue of the sky.
  float warm = (1.0 - exp(-0.4 * far)) * (aside > 0.0 ? 0.75 : 1.0);
  // The sand lights the foot of the walls.
  light *= (1.0 + 0.9 * exp(-1.6 * p.y)) * (0.4 + 0.6 * ramp(far, 0.3, 3.2));
  return stone * mix((0.6 * dot(light, float3(0.2126, 0.7152, 0.0722)) + 0.04) * palette(0.7, 4, u), 2.5 * light, warm);
}

/** The same with the haze before it. `up`: it left through the top. */
inline float3 canyonHazed(float3 eye, float3 aim, float far, bool up, texture2d<float> t0, sampler smp, constant float4* u) {
  float3 light = up ? canyonSkyLight(u) : canyonSeen(eye + aim * far, aim, far, t0, smp, u);
  return mix(1.2 * palette(0.7, 4, u), light, exp(-pow(far * 0.16 * u[3].w, 1.5)));
}

inline float4 canyonPassMain(float2 frag, texture2d<float> t0, texture2d<float> t1, sampler smp, constant float4* u) {
  float2 uv = frag / u[0].xy;
  float3 eye;
  float3 aim;
  canyonLook(uv, eye, aim, u);
  // The nearest that the rough pass found around this pixel.
  float2 e = 4.0 / u[0].xy;
  float near = max(t1.sample(smp, topUv(uv), level(0.0)).x, max(max(t1.sample(smp, topUv(uv + e), level(0.0)).x, t1.sample(smp, topUv(uv - e), level(0.0)).x),
    max(t1.sample(smp, topUv(uv + float2(e.x, -e.y)), level(0.0)).x, t1.sample(smp, topUv(uv + float2(-e.x, e.y)), level(0.0)).x)));
  float t = 0.96 / near;
  float last = aim.y < 0.0 ? -eye.y / aim.y : (CANYON_HIGH - eye.y) / max(aim.y, 1e-4);
  float before = t;
  float size = texel(u) / canyonLens(u);
  float was = -1.0;
  float rim = 0.0;
  float cover = 0.0;
  bool out_ = false;
  for (int i = 0; i < CANYON_STEPS; i++) {
    // The wall begins half a pixel deep, so that an edge can cover any part of a pixel.
    float deep = canyonDeepAt(eye + aim * t, t0, smp, u) - 0.5 * size * t;
    if (deep > 0.0) {
      // Back to the face, between the last two places, until they are close to each other.
      for (int k = 0; k < 8 && t - before > 0.3 * size * t; k++) {
        float at = mix(before, t, clamp(was / (was - deep), 0.05, 0.95));
        float there = canyonDeepAt(eye + aim * at, t0, smp, u) - 0.5 * size * at;
        if (there > 0.0) {
          t = at;
          deep = there;
        } else {
          before = at;
          was = there;
        }
      }
      t = mix(before, t, was / (was - deep));
      break;
    }
    float part = clamp(1.0 + deep / (size * t), 0.0, 1.0);
    if (part > cover) {
      cover = part;
      rim = t;
    }
    if (t >= last) {
      out_ = aim.y >= 0.0;
      break;
    }
    was = deep;
    before = t;
    t = min(t + max(-0.6 * deep, 0.01 * (1.0 + t) * (1.0 + 0.06 * float(i))), last);
  }
  float3 light = canyonHazed(eye, aim, t, out_, t0, smp, u);
  if (cover > 0.02 && t - rim > 0.1 * rim) light = mix(light, canyonHazed(eye, aim, rim, false, t0, smp, u), cover);
  return present(1.0 - exp(-0.9 * light), frag, u);
}

// ---------------------------------------------------------------- Cloudbank
// Cloudbank: under a heavy layer of cloud, with a low sun that lights its edges.
//
// - `u[3] = (where the lightest place under the cloud is, across and up, 0 to 1;
//   how large the clouds are; how rough their billows are)`.
// - `u[4] = (the sun, across and up, 0 to 1; how much it stands behind; haze)`.
// - Palette: 0 the shade, 0.35 the air in the light, 0.7 the dull air, 1 the sun.
//
// The cloud never changes its shape, only its place, so all of that is worked
// out once. `Bump` makes round billows, `Mass` the
// large masses, and `Volume` how much cloud the light has to
// cross. `Roof` then looks at the layer from below on three
// slants, for the left, the middle and the right of the picture, and keeps how
// deep it hangs there and its light. A frame walks to that surface and never
// into the cloud: `Shape` finds it roughly, `Look`
// exactly, with one read for each step, and the last pass smooths the stairs
// on its edges.
//
// Billows from the distance to the nearest of many points: Steven Worley, "A
// Cellular Texture Basis Function", SIGGRAPH 1996. Long steps where nothing is
// near: John C. Hart, "Sphere Tracing", The Visual Computer 12, 1996. Light
// that bounces as light that crosses less cloud: Magnus Wrenninge and others,
// "Oz: The Great and Volumetric", SIGGRAPH 2013.

constant float CLOUDBANK_LENS = 1.7;

/** The shape's floors: this wide and deep seen from above, so many of them, in 8 columns. */
constant float CLOUDBANK_FLOOR = 64.0;

constant float CLOUDBANK_FLOORS = 32.0;

/** All of them in one picture. */
constant float2 CLOUDBANK_BODY = float2(512.0, 256.0);

/** The picture that a frame reads: the shape, the light in it and the billows. */
constant float2 CLOUDBANK_VOLUME = float2(1536.0, 512.0);

inline float cloudbankEyeLine(constant float4* u) { return u[3].y; }

inline float3 cloudbankLookOf(float2 uv, constant float4* u) { return normalize(float3((uv - float2(0.5, cloudbankEyeLine(u))) * frame(u), CLOUDBANK_LENS)); }

inline float3 cloudbankSunWay(constant float4* u) {
  float2 at = (u[4].xy - float2(0.5, cloudbankEyeLine(u))) * frame(u);
  return normalize(float3(at.x, min(at.y, 0.12), mix(-0.6, CLOUDBANK_LENS, u[4].z)));
}

/** A place in the body, 2 wide, 1 high and 2 deep, as a texel and a floor. */
inline float3 cloudbankSpot(float3 p) {
  float2 across = p.xz * 0.5 + 0.5;
  across -= floor(across);
  return float3(0.5 + min(across, float2(0.9999)) * (CLOUDBANK_FLOOR - 1.0), (CLOUDBANK_FLOORS - 1.0) * clamp(p.y, 0.0, 0.9999));
}

/** Each texel holds two floors in a row, so one read is enough. */
inline float2 cloudbankInFloors(texture2d<float> from, float3 at, float tile, float2 corner, float2 all, sampler smp) {
  float low = floor(at.z);
  float4 two = from.sample(smp, topUv((corner + at.xy + float2(gl_mod(low, 8.0), floor(low / 8.0)) * tile) / all), level(0.0));
  return mix(two.xz, two.yw, at.z - low);
}

/** The place in the body that a texel of the floors stands for. */
inline float3 cloudbankPlaceOf(float2 at) {
  float2 tile = floor(at / CLOUDBANK_FLOOR);
  float2 across = (at - tile * CLOUDBANK_FLOOR) / (CLOUDBANK_FLOOR - 1.0) * 2.0 - 1.0;
  return float3(across.x, (tile.x + tile.y * 8.0) / (CLOUDBANK_FLOORS - 1.0), across.y);
}

/** The map: three of them side by side, as seen from the left, the middle and the right, each in three sizes. */
constant float2 CLOUDBANK_ROOF = float2(3072.0, 768.0);

/** A size's corner, and how many texels it is across and deep. */
inline float4 cloudbankLeafOf(float level) {
  return level < 0.5 ? float4(0.0, 0.0, 1024.0, 512.0) : level < 1.5 ? float4(0.0, 512.0, 512.0, 256.0) : float4(512.0, 512.0, 256.0, 256.0);
}

/** The shape of the whole picture; `frame()` is that of the drawing, and a map has another one. */
inline float2 cloudbankView(constant float4* u) { return u[1].xy / min(u[1].x, u[1].y); }

/** The slant of the maps. A look that is steeper or flatter than its map meets a little of what a map can't hold. */
inline float cloudbankSlant(constant float4* u) { return 0.7 * CLOUDBANK_LENS / ((1.0 - cloudbankEyeLine(u)) * cloudbankView(u).y); }

/** Which way map 0, 1 or 2 looks: so far to the side for each step ahead, near the middle of its third of the picture. */
inline float cloudbankSideways(float side, constant float4* u) { return (side - 1.0) * 0.3 * cloudbankView(u).x / CLOUDBANK_LENS; }

/**
 * Round billows: 1 on a point, falling with the square of the distance to it. A
 * block of `many` cells on each side has one point in every cell and repeats.
 * The nearest point is in the place's own cell or one that touches it.
 */
inline float cloudbankCells(float3 p, float many, uint seed) {
  float3 place = p * many;
  float3 first = floor(place) - 1.0;
  float height = 0.0;
  for (int floor_ = 0; floor_ < 3; floor_++) {
    for (int row = 0; row < 3; row++) {
      for (int column = 0; column < 3; column++) {
        float3 home = first + float3(float(column), float(row), float(floor_));
        float3 same = gl_mod3(home, many);
        float3 point_ = home + random3(hashCell(same.xy + same.z * 37.0, seed));
        float away = distance(place, point_);
        height = max(height, 1.0 - away * away);
      }
    }
  }
  return height;
}

inline float2 cloudbankBumpsAt(float3 p) {
  return float2(0.58 * cloudbankCells(p, 4.0, 1u) + 0.28 * cloudbankCells(p, 8.0, 2u) + 0.14 * cloudbankCells(p, 16.0, 3u),
    0.6 * cloudbankCells(p, 3.0, 4u) + 0.4 * cloudbankCells(p, 6.0, 5u));
}

inline float4 cloudbankPassBump(float2 frag, constant float4* u) {
  float2 at = floor(frag);
  float2 tile = floor(at / 64.0);
  float2 across = (at - tile * 64.0 - 0.5) / 62.0;
  float3 p = float3(across.x, (tile.x + tile.y * 8.0) / 64.0, across.y);
  return float4(cloudbankBumpsAt(p), cloudbankBumpsAt(p + float3(0.0, 1.0 / 64.0, 0.0))).xzyw;
}

/** The billows, 0 in the creases and 1 on top, and in y soft lumps. They repeat every 1. */
inline float2 cloudbankBumps(texture2d<float> from, float3 p, float2 corner, float2 all, sampler smp) {
  p -= floor(p);
  return cloudbankInFloors(from, float3(1.0 + 62.0 * p.xz, 64.0 * p.y), 64.0, corner, all, smp);
}

inline float2 cloudbankRawBump(float3 p, texture2d<float> t0, sampler smp) { return cloudbankBumps(t0, p, float2(0.0), float2(512.0), smp); }

/**
 * Two distances as one, without a crease. Closer to each other than `reach`,
 * the smaller one is lowered by `reach * (u^2 + u^3) / 10`, where `u` falls from
 * 1 at the crease to 0 at `reach`. Its slope is a half at the crease, so what
 * comes from both sides meets there in one direction, and 0 at the far end.
 */
inline float cloudbankJoined(float a, float b, float reach) {
  float u = 1.0 - min(abs(b - a) / reach, 1.0);
  float lowered = 0.1 * reach * u * u * (1.0 + u);
  return min(a, b) - lowered;
}

/** Balls over balls: a column, and on each of its balls some smaller ones. */
inline float cloudbankTower(float3 p, float wide, float tall, uint seed, float far) {
  for (int i = 0; i < 5; i++) {
    float3 a = random3(hashCell(float2(float(i), 0.0), seed)) - 0.5;
    float up = float(i) / 4.0;
    float r = wide * (1.0 - 0.45 * up) * (1.0 + 0.4 * a.z);
    float3 c = float3(0.7 * wide * a.x + 0.12 * tall * up, 0.25 * wide + tall * up, 0.7 * wide * a.y);
    float body = length(p - c) - r;
    if (body < far + r) {
      far = cloudbankJoined(far, body, 0.5 * r);
      for (int j = 0; j < 7; j++) {
        float3 b = random3(hashCell(float2(float(j), float(i + 1)), seed));
        float3 way = normalize(float3(b.x - 0.5, 0.7 * b.y - 0.15, b.z - 0.5));
        float small = r * (0.3 + 0.3 * fract(b.y * 7.0));
        far = cloudbankJoined(far, length(p - c - way * r) - small, 0.375 * small);
      }
    }
  }
  return far;
}

/** How far outside the cloud, and in y how rough it is there. */
inline float2 cloudbankMassAt(float3 p, texture2d<float> t0, sampler smp, constant float4* u) {
  float3 q = p * 0.5 + 3.7 * random3(seedOf(3u, u));
  float far = 9.0;
  float rough = 0.5 + 0.7 * ramp(cloudbankRawBump(q + 0.2, t0, smp).y, 0.45, 0.8);
  float2 cell = floor((p.xz + 1.0) * 2.5);
  for (int i = 0; i < 9; i++) {
    float2 near = cell + float2(float(i % 3), float(i / 3)) - 1.0;
    float2 same = gl_mod2(near, 5.0);
    float3 a = random3(hashCell(same, seedOf(1u, u)));
    float2 foot = (near + 0.15 + 0.7 * a.xy) * 0.4 - 1.0;
    far = cloudbankTower(p - float3(foot.x, 0.12, foot.y), 0.12 + 0.1 * a.z, 0.45 * a.y * a.y * a.y, hash(uint2(same) + seedOf(2u, u)), far);
  }
  far = cloudbankJoined(far, p.y - 0.2, 0.15);
  return float2(far - 0.12 * (cloudbankRawBump(q, t0, smp).x - 0.5) - 0.07 * rough * (cloudbankRawBump(q * 2.0 + 0.4, t0, smp).x - 0.5),
    rough * (0.4 + 0.6 * ramp(p.y, 0.15, 0.5)));
}

inline float4 cloudbankPassMass(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float3 p = cloudbankPlaceOf(floor(frag));
  return float4(cloudbankMassAt(p, t0, smp, u), cloudbankMassAt(p + float3(0.0, 1.0 / (CLOUDBANK_FLOORS - 1.0), 0.0), t0, smp, u)).xzyw;
}

/** How much cloud there is that way. */
inline float cloudbankCrossed(float3 p, float3 way, float t, float pace, texture2d<float> t0, sampler smp) {
  float sum = 0.0;
  for (int i = 0; i < 14; i++) {
    float3 q = p + way * t;
    if (q.y < 1.0) {
      sum += ramp(cloudbankInFloors(t0, cloudbankSpot(q), CLOUDBANK_FLOOR, float2(0.0), CLOUDBANK_BODY, smp).x, 0.02, -0.06) * pace
        * clamp(q.y / pace + 0.5, 0.0, 1.0);
    }
    t += pace;
    pace *= 1.13;
  }
  return sum;
}

/** The part of the sky that is seen from there. */
inline float cloudbankOpen(float3 p, texture2d<float> t0, sampler smp) {
  float sum = exp(-7.0 * cloudbankCrossed(p, float3(0.0, 1.0, 0.0), 0.04, 0.03, t0, smp));
  for (int i = 0; i < 5; i++) {
    float turn = 1.2566 * float(i);
    sum += exp(-7.0 * cloudbankCrossed(p, float3(0.8 * cos(turn), 0.6, 0.8 * sin(turn)), 0.04, 0.03, t0, smp));
  }
  return sum / 6.0;
}

inline float4 cloudbankPassVolume(float2 frag, texture2d<float> t0, texture2d<float> t1, sampler smp, constant float4* u) {
  float2 at = floor(frag);
  if (at.x < CLOUDBANK_BODY.x) {
    return at.y < CLOUDBANK_BODY.y ? t0.sample(smp, topUv((at + 0.5) / CLOUDBANK_BODY), level(0.0)) : float4(0.0);
  }
  at.x -= CLOUDBANK_BODY.x;
  if (at.x >= CLOUDBANK_BODY.x) {
    at.x -= CLOUDBANK_BODY.x;
    return t1.sample(smp, topUv((at + 0.5) / 512.0), level(0.0));
  }
  float3 p = cloudbankPlaceOf(at);
  float3 after = p + float3(0.0, 1.0 / (CLOUDBANK_FLOORS - 1.0), 0.0);
  // The layer is kept upside down: its towers hang from the sky.
  float3 way = cloudbankSunWay(u) * float3(1.0, -1.0, 1.0);
  return float4(cloudbankCrossed(p, way, 0.05, 0.02, t0, smp), cloudbankCrossed(after, way, 0.05, 0.02, t0, smp), cloudbankOpen(p, t0, smp), cloudbankOpen(after, t0, smp));
}

inline float2 cloudbankMass(float3 p, texture2d<float> t0, sampler smp) { return cloudbankInFloors(t0, cloudbankSpot(p), CLOUDBANK_FLOOR, float2(0.0), CLOUDBANK_VOLUME, smp); }

inline float2 cloudbankBump(float3 p, texture2d<float> t0, sampler smp) { return cloudbankBumps(t0, p, float2(2.0 * CLOUDBANK_BODY.x, 0.0), CLOUDBANK_VOLUME, smp); }

/** How much cloud the sun has to cross to a place, and how much sky it sees. */
inline float2 cloudbankLamp(float3 p, texture2d<float> t0, sampler smp) { return cloudbankInFloors(t0, cloudbankSpot(p), CLOUDBANK_FLOOR, float2(CLOUDBANK_BODY.x, 0.0), CLOUDBANK_VOLUME, smp); }

/** How far outside the cloud a place is with its billows on it, how high on a
 *  billow, and in z the first without them. */
inline float3 cloudbankOutside(float3 p, float wide, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 two = cloudbankMass(p, t0, smp);
  float far = min(two.x, p.y - 0.02);
  float high = 0.5;
  float rough = u[3].w * two.y;
  if (far < 0.16) {
    // The small ones rise faster.
    high = mix(0.5, cloudbankBump(p * 2.0, t0, smp).x, detailFade(30.0 * wide));
    far -= 0.33 * rough * (high - 0.5) * ramp(far, 0.16, 0.0);
    if (far < 0.05 && wide < 0.006) {
      float fine = (cloudbankBump(p * 7.0, t0, smp).x - 0.5) * detailFade(60.0 * wide);
      far -= 0.12 * rough * fine * ramp(far, 0.05, 0.0);
      high += 0.4 * fine;
    }
  }
  return float3(far, high, two.x);
}

/** The first of the cloud that a slanted look from above meets, and its light. */
inline float4 cloudbankPassRoof(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 at = floor(frag);
  float side = floor(at.x / 1024.0);
  at.x -= side * 1024.0;
  float level = at.y < 512.0 ? 0.0 : at.x < 512.0 ? 1.0 : 2.0;
  float4 leaf = cloudbankLeafOf(level);
  at -= leaf.xy;
  if (at.x >= leaf.z) {
    return float4(0.0);
  }
  float2 across = at / (leaf.zw - 1.0) * 2.0 - 1.0;
  float wide = 0.4 * 2.0 / leaf.z;
  float3 way = float3(cloudbankSideways(side, u) * cloudbankSlant(u), -1.0, cloudbankSlant(u));
  float pace = 1.0 / length(way);
  float3 p = float3(across.x, 1.0, across.y - cloudbankSlant(u));
  float down = 0.0;
  float before = 0.0;
  float was = 1.0;
  float3 found = float3(1.0);
  for (int i = 0; i < 160; i++) {
    found = cloudbankOutside(p + way * down, wide, t0, smp, u);
    if (found.x < 0.0) break;
    was = found.x;
    before = down;
    down += max(0.6 * found.x, 0.0015) * pace;
  }
  for (int i = 0; i < 6; i++) {
    float mid = 0.5 * (before + down);
    if (cloudbankOutside(p + way * mid, wide, t0, smp, u).x < 0.0) down = mid; else before = mid;
  }
  p += way * down;
  float high = p.y;
  // The light a little inside, where the eye gets it from.
  p += way * pace * 0.006;
  found = cloudbankOutside(p, wide, t0, smp, u);
  float2 sunAt = (u[4].xy - float2(0.5, cloudbankEyeLine(u))) * cloudbankView(u);
  float3 sun = normalize(float3(sunAt.x, -min(sunAt.y, 0.12), mix(-0.6, CLOUDBANK_LENS, u[4].z)));
  float2 lit = cloudbankLamp(p, t0, smp);
  float near = 0.02 * ramp(cloudbankOutside(p + sun * 0.015, wide, t0, smp, u).x, 0.01, -0.02)
    + 0.03 * ramp(cloudbankOutside(p + sun * 0.045, wide, t0, smp, u).x, 0.01, -0.03);
  float deep = 120.0 * (lit.x + near);
  // What looks up and to the eye gets the light of the sky: that shapes the shade.
  float fill = clamp(0.5 + 2.2 * (cloudbankMass(p + float3(-0.09, 0.15, -0.13), t0, smp).x - found.z), 0.0, 1.0);
  float crease = mix(0.7, ramp(found.y, 0.2, 0.75), 0.25 + 0.75 * exp(-0.2 * deep));
  return float4(high, min(deep, 60.0), mix(0.6, 1.3, fill) * mix(0.75, 1.0, crease),
    (0.36 + 0.64 * lit.y) * mix(0.5, 1.1, crease) * mix(0.45, 1.45, fill));
}

inline float cloudbankScatter(float facing, float forward) {
  float even = 1.0 + forward * (forward - 2.0 * facing);
  return (1.0 - forward * forward) / (even * sqrt(even));
}

/** The dull air under the cloud: light only where the sun comes in, and rain. */
inline float3 cloudbankAir(float3 look, float3 sun, constant float4* u) {
  float near = 1.0 - dot(look, sun);
  float2 side = look.xy / look.z;
  float turn = loopTurn(u);
  float fall = side.x + 0.35 * side.y;
  float rain = 0.5 + 0.2 * sin(11.0 * fall + 2.0 * sin(4.3 * fall + turn)) + 0.13 * sin(27.0 * fall + 3.0 * sin(7.1 * fall - turn));
  float3 light = mix(palette(0.7, 4, u), palette(0.35, 4, u),
    exp(-7.0 * (1.0 - dot(normalize(look.xz), normalize(sun.xz)))) * clamp(1.25 - 0.7 * rain, 0.0, 1.0));
  light *= 1.0 - 0.3 * rain * exp(-9.0 * max(look.y, 0.0));
  return light + (1.0 - light) * paletteEnd(4, u) * (0.2 * exp(-14.0 * near) + 0.8 * exp(-70.0 * near)) * u[4].z;
}

/** From a place under the layer to the light spot that was asked for. */
inline float2 cloudbankFromSpot(float2 at, float far, constant float4* u) { return at - float2((u[3].x - 0.5) * frame(u).x * far / CLOUDBANK_LENS, far); }

/** The map for a look. */
inline float cloudbankSideOf(float3 look, constant float4* u) { return clamp(floor(1.5 + 3.0 * look.x / look.z * CLOUDBANK_LENS / cloudbankView(u).x), 0.0, 2.0); }

/** So far away the haze has swallowed the cloud. */
constant float CLOUDBANK_GONE = 14.0;

/** The eye under the layer; the layer is kept upside down, so it looks down on it. */
struct CloudbankWalk {
  float3 look;
  float tall;
  float2 eye;
  /** The map for this look, and how far the look goes aside and ahead on it for each step down. */
  float side;
  float2 lean;
  /** How far the wind has carried the cloud: once over its map in a loop. */
  float wind;
  float start;
  float end;
};

inline CloudbankWalk cloudbankWalkOf(float2 uv, constant float4* u) {
  CloudbankWalk walk;
  walk.look = cloudbankLookOf(uv, u) * float3(1.0, -1.0, 1.0);
  walk.tall = 1.1 + 0.3 * frame(u).y * frame(u).y / u[3].z;
  walk.eye = 60.0 * random2(seedOf(7u, u));
  walk.side = cloudbankSideOf(walk.look, u);
  walk.lean = float2(cloudbankSideways(walk.side, u), 1.0) * cloudbankSlant(u);
  walk.wind = 2.0 * u[0].z / u[2].x;
  float down = min(walk.look.y, -0.003);
  walk.start = max((1.0 - walk.tall) / down, 0.05);
  walk.end = min(walk.tall / -down, CLOUDBANK_GONE);
  return walk;
}

/** A wave as `sin`, out of two parabolas: a frame needs six for each step. */
inline float3 cloudbankWave(float3 x) {
  x = fract(x / TAU) - 0.5;
  return x * (16.0 * abs(x) - 8.0);
}

/** A place `t` along the walk, on the map and in y as it is. */
inline float3 cloudbankBodyAt(CloudbankWalk walk, float t, constant float4* u) {
  float3 at = float3(walk.eye.x, walk.tall, walk.eye.y) + walk.look * t;
  // The layer hangs lower here and there, and its large masses swell and shrink to the sides. Swelling up and down
  // would tilt the looks out of what the slanted map can hold.
  float3 low = cloudbankWave(float3(at.x * 0.83, at.z * 0.31 + 0.7 * at.x, at.z * 0.47 - 0.9 * at.x));
  float2 swell = 0.02 * cloudbankWave(float3(5.0 * at.y + loopTurn(u), 5.0 * at.x + loopTurn(u) + 4.0, 0.0)).xy;
  float y = at.y + 0.05 * (low.x + low.y + low.z + 0.3);
  return float3(at.x + swell.x - walk.lean.x * (1.0 - y), y, at.z + swell.y + walk.wind + walk.lean.y * y);
}

/** A size of a look's map on the picture: its corner and its extent. */
inline float4 cloudbankPageOf(float level, float side) {
  float4 leaf = cloudbankLeafOf(level);
  return float4(leaf.xy + float2(1024.0 * side, 0.0) + 0.5, leaf.zw - 1.0) / CLOUDBANK_ROOF.xyxy;
}

inline float4 cloudbankRoof(float3 p, float4 page, texture2d<float> t0, sampler smp) {
  return t0.sample(smp, topUv(page.xy + min(fract(p.xz * 0.5 + 0.5), float2(0.9999)) * page.zw), level(0.0));
}

/** How fast a look can come nearer to the cloud, for each step along it. */
inline float cloudbankHurry(CloudbankWalk walk) {
  return -walk.look.y + 2.0 * abs(walk.look.x + walk.lean.x * walk.look.y) + abs(walk.look.z + walk.lean.y * walk.look.y);
}

/** Steps grow with the distance, faster and faster: the haze hides what they miss. */
inline float cloudbankStepOut(float t) { return 0.0001 * t * t * t; }

/** How far it is clear around a pixel, as 1 / the distance. */
inline float4 cloudbankPassShape(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  CloudbankWalk walk = cloudbankWalkOf(frag / u[0].xy, u);
  float pixel = texel(u) / CLOUDBANK_LENS;
  float t = walk.start;
  float clear_ = t;
  float rate = 1.0 / cloudbankHurry(walk);
  float4 page = cloudbankPageOf(1.0, walk.side);
  for (int i = 0; i < 160; i++) {
    float3 p = cloudbankBodyAt(walk, t, u);
    float gap = p.y - cloudbankRoof(p, page, t0, smp).x - 2.0 * pixel * t;
    if (gap < 0.0 || t > walk.end) break;
    clear_ = t;
    t += max(min(0.8 * gap * rate, 0.06 * t), 0.006 + 2.0 * pixel * t + cloudbankStepOut(t));
  }
  return float4(1.0 / clear_, 0.0, 0.0, 1.0);
}

constant int CLOUDBANK_STEPS = 56;

/** The cloud's light at a place of the map, with the haze before it. */
inline float3 cloudbankShine(float4 kept, CloudbankWalk walk, float t, float2 glow, float wide, float3 dull, constant float4* u) {
  float2 at = walk.look.xz * t;
  float deep = kept.y;
  float3 way = exp(-deep * float3(1.0, 0.25, 0.06)) * float3(1.6, 0.5, 0.16) * float3(1.0, kept.z, kept.z);
  // The sun comes in by one opening, and a little by another over the head.
  float2 off = cloudbankFromSpot(at, 3.2, u);
  float2 high = cloudbankFromSpot(at, 0.9, u) + float2(0.6, 0.0);
  way *= float3(0.06, 0.06, 0.02) + exp(-dot(off * off, float2(0.5, 0.3))) + float3(0.3, 0.25, 0.06) * exp(-1.5 * dot(high, high));
  // Far away an edge is thinner than a pixel, and burns less.
  way.x *= exp(-150.0 * wide);
  float all = way.x * glow.x + way.y * glow.y + way.z;
  float3 color = paletteEnd(4, u) * all * 0.8 + paletteStart(u) * kept.w;
  return mix(dull, color, exp(-(0.01 + 0.2 * u[4].w * u[4].w) * t * (1.2 + 0.12 * t)) * ramp(t, CLOUDBANK_GONE, 0.6 * CLOUDBANK_GONE));
}

inline float4 cloudbankPassLook(float2 frag, texture2d<float> t0, texture2d<float> t1, sampler smp, constant float4* u) {
  float2 uv = frag / u[0].xy;
  float3 sun = cloudbankSunWay(u);
  float3 ahead = cloudbankLookOf(uv, u);
  CloudbankWalk walk = cloudbankWalkOf(uv, u);
  float3 look = walk.look;
  if (look.y > -0.003) {
    return float4(sqrt(max(cloudbankAir(ahead, sun, u) * mix(0.25, 1.0, exp(min(ahead.y, 0.0) * 26.0)), float3(0.0))), 1.0);
  }
  sun.y = -sun.y;
  float facing = dot(look, sun);
  // How much of the sun's light the cloud throws to the eye: at its rim, and from a little deeper.
  float2 glow = float2(0.5 * cloudbankScatter(facing, 0.8) + 0.6 * cloudbankScatter(facing, -0.15), 0.5 * cloudbankScatter(facing, 0.45) + 0.5);
  float pixel = texel(u) / CLOUDBANK_LENS;
  // The nearest that the rough pass found around this pixel.
  float2 e = 4.0 / u[0].xy;
  float near = max(t1.sample(smp, topUv(uv), level(0.0)).x, max(max(t1.sample(smp, topUv(uv + e), level(0.0)).x, t1.sample(smp, topUv(uv - e), level(0.0)).x),
    max(t1.sample(smp, topUv(uv + float2(e.x, -e.y)), level(0.0)).x, t1.sample(smp, topUv(uv + float2(-e.x, e.y)), level(0.0)).x)));
  float t = max(walk.start, 0.99 / near);
  float3 low = cloudbankAir(normalize(float3(look.x, 0.004, look.z)), sun, u);
  float3 dull = mix(palette(0.7, 4, u), -log(1.0 - min(low, float3(0.97))) / 1.35, ramp(look.y, -0.24, 0.0));
  float rate = 1.0 / cloudbankHurry(walk);
  // One loop with one read in each turn, whether a look still walks or is on its way back to the face it has
  // crossed: neighbours on a chip wait for each other.
  float before = t;
  float was = 1.0;
  float gap = 1.0;
  int tries = 0;
  float4 kept = float4(0.0);
  for (int i = 0; i < CLOUDBANK_STEPS && t <= walk.end; i++) {
    float wide = pixel * t;
    float here = tries == 0 ? t : mix(before, t, tries > 2 ? 0.5 : clamp(was / (was - gap), 0.05, 0.95));
    float3 p = cloudbankBodyAt(walk, here, u);
    float4 there = cloudbankRoof(p, cloudbankPageOf(floor(ramp(wide, 0.0012, 0.0045) * 2.0 + 0.5), walk.side), t0, smp);
    float far = p.y - there.x;
    if (far < 0.0) {
      kept = there;
      t = here;
      gap = far;
      tries = max(tries, 1);
    } else {
      before = here;
      was = far;
      if (tries == 0) t += max(min(0.8 * far * rate, 0.04 * t), 0.0016 + 1.5 * wide * (1.0 + 0.1 * float(i)) + cloudbankStepOut(t));
    }
    if (tries > 0) {
      tries++;
      if (tries > 7 || t - before <= 0.4 * wide) break;
    }
  }
  // Beyond the end of the walk there is only haze.
  float3 light = 1.0 - exp(-1.35 * (t <= walk.end ? cloudbankShine(kept, walk, t, glow, pixel * t, dull, u) : dull));
  return float4(sqrt(max(light, float3(0.0))), 1.0);
}

/** A step in brightness from which on an edge is smoothed in full. */
constant float CLOUDBANK_EDGE = 0.10;

/** The last step: along an edge its stairs are smoothed, all else stays as it was drawn. */
inline float4 cloudbankPassMain(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  float2 uv = frag / u[0].xy;
  float2 e = 1.0 / u[0].xy;
  float3 color = t0.sample(smp, topUv(uv), level(0.0)).rgb;
  float3 a = t0.sample(smp, topUv(uv + e * float2(-0.5, -0.5)), level(0.0)).rgb;
  float3 b = t0.sample(smp, topUv(uv + e * float2(0.5, -0.5)), level(0.0)).rgb;
  float3 c = t0.sample(smp, topUv(uv + e * float2(-0.5, 0.5)), level(0.0)).rgb;
  float3 d = t0.sample(smp, topUv(uv + e * float2(0.5, 0.5)), level(0.0)).rgb;
  // Green is close enough to how bright it looks.
  float2 rise = float2(b.g + d.g - a.g - c.g, c.g + d.g - a.g - b.g);
  float steep = max(abs(rise.x), abs(rise.y));
  if (steep > 0.3 * CLOUDBANK_EDGE) {
    float2 way = e * float2(-rise.y, rise.x) / steep;
    float3 along = 0.25 * (t0.sample(smp, topUv(uv + 0.6 * way), level(0.0)).rgb + t0.sample(smp, topUv(uv - 0.6 * way), level(0.0)).rgb
      + t0.sample(smp, topUv(uv + 1.7 * way), level(0.0)).rgb + t0.sample(smp, topUv(uv - 1.7 * way), level(0.0)).rgb);
    color = mix(color, along, ramp(steep, 0.3 * CLOUDBANK_EDGE, CLOUDBANK_EDGE));
  }
  return present(color * color, frag, u);
}

// ---------------------------------------------------------------- Frost
// Frost: two drops of ink that run into damp paper and freeze along its fibres.
//
// - `u[3] = (first drop x, y from the lower left corner 0 to 1, second drop x, y)`.
// - `u[4] = (size of a drop in short sides, strength, how much the edge fingers, how soft it is)`.
// - Palette: 0.3 the paper, 0.7 and 1 the two inks, 0.85 their rim.
//
// The ink moves straight away from its drop, faster along the fibres, and the
// speed at a place never changes: only the time runs slower and slower. So a
// pixel's ink is found by walking back towards the drop, and how much it has
// thinned out is the ratio of the speeds at both ends. Nothing is remembered
// between two frames, and the loop closes by itself.
//
// Two drawings are made once and kept: `Paper` (how fast ink runs,
// and the light on the fibres) and `Fingers` (eight tiles: the
// uneven edge of the four dyes of both drops, and over them a small soft copy of
// the paper for the walk).

/** The ink's lengths are in this many short sides of the picture. */
constant float FROST_TANK = 1.35;

/** Half a tile of fingers, in sizes of a drop. */
constant float FROST_REACH = 2.4;

/** The second picture: the tiles, and above them the small paper. */
constant float2 FROST_KEPT = float2(768.0, 656.0);

constant float2 FROST_TILES = float2(768.0, 384.0);
constant float2 FROST_SMALL = float2(480.0, 270.0);

inline float2 frostCentered(float2 uv, constant float4* u) { return (uv - 0.5) * frame(u); }

/** Two noises that stand still, for a little more than the price of one. */
inline float2 frostTwin(float2 p, uint seed) {
  float2 cell = floor(p);
  float2 f = p - cell;
  float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  float2 sum = float2(0.0);
  for (int i = 0; i < 4; i++) {
    float2 c = float2(float(i & 1), float(i >> 1));
    uint bits = hashCell(cell + c, seed);
    float2 near = f - c;
    float2 part = mix(1.0 - w, w, c);
    sum += part.x * part.y * float2(dot(random2(bits) * 2.0 - 1.0, near), dot(random2(hash(uint2(bits, 7u))) * 2.0 - 1.0, near));
  }
  return sum;
}

/** How fast ink runs in x, and how high the paper is in y. `p` in short sides. */
inline float2 frostFibres(float2 p, constant float4* u) {
  float2 q = p + 0.03 * frostTwin(p * 5.0, seedOf(5u, u));
  float threads = 0.0;
  for (int i = 0; i < 6; i++) {
    float turn = 2.4 * float(i) + 0.4;
    float2 way = float2(cos(turn), sin(turn));
    float2 along = float2(dot(way, q), way.x * q.y - way.y * q.x);
    float2 n = frostTwin(along * float2(4.0, 90.0) + 17.0 * float(i), seedOf(6u, u));
    threads = max(threads, ramp(abs(n.x), 0.09, 0.0) * ramp(n.y, -0.1, 0.3));
  }
  float2 cloud = float2(0.0);
  float2 at = p * 1.4;
  float part = 0.5;
  for (int i = 0; i < 9; i++) {
    at = float2(0.8 * at.x - 0.6 * at.y, 0.6 * at.x + 0.8 * at.y) * 1.8 + 3.7;
    cloud += part * frostTwin(at, seedOf(7u, u));
    part *= 0.85;
  }
  return float2(max(0.8 + 0.55 * cloud.x + 0.45 * threads, 0.1), 0.6 * threads + cloud.y);
}

inline float4 frostPassPaper(float2 frag, constant float4* u) {
  float2 p = frostCentered(frag / u[0].xy, u);
  // The light grazes the fibres: half a line of a 1080-line picture to each side.
  float2 aside = float2(-0.5, 0.5) * PX;
  float2 here = frostFibres(p, u);
  float lean = frostFibres(p + aside, u).y - frostFibres(p - aside, u).y;
  float light = 1.0 + 0.035 * clamp(lean / PX * 0.02, -1.0, 1.0) + 0.02 * here.y;
  return float4(here, light, 1.0);
}

inline float2 frostFingers(float2 p, float dye, float drop, constant float4* u) {
  float2 q = p + 31.0 * floor(dye * 0.5) + 57.0 * drop;
  bool other = gl_mod(dye, 2.0) > 0.5;
  return mix(0.1, 1.5, u[4].z)
    * (frostTwin(q * 1.3 + (other ? 21.0 : 0.0), seedOf(1u, u)) + 0.6 * frostTwin(q * 3.1 + (other ? 53.0 : 0.0), seedOf(2u, u)));
}

/** Per tile: where the ink of a place came from in xy, and how much it is squeezed
 *  in z. Above: how fast ink runs in a wider piece of paper. */
inline float4 frostPassFingers(float2 frag, texture2d<float> t0, sampler smp, constant float4* u) {
  if (frag.y > FROST_TILES.y + 1.0) {
    float2 uv = (frag - float2(0.0, FROST_TILES.y + 2.0)) / FROST_SMALL;
    float sum = 0.0;
    for (int i = 0; i < 16; i++) {
      float2 off = (float2(float(i & 3), float(i >> 2)) - 1.5) / 4.0;
      sum += t0.sample(smp, topUv(clamp(uv + off / FROST_SMALL, 0.0, 1.0)), level(0.0)).x;
    }
    return float4(sum / 16.0, 0.0, 0.0, 1.0);
  }
  float2 at = frag / FROST_TILES * float2(4.0, 2.0);
  float2 tile = floor(at);
  float2 p = (at - tile - 0.5) * 2.0 * FROST_REACH;
  float2 moved = frostFingers(p, tile.x, tile.y, u);
  float2 x = float2(0.01, 0.0);
  float2 dx = (frostFingers(p + x.xy, tile.x, tile.y, u) - frostFingers(p - x.xy, tile.x, tile.y, u)) / 0.02;
  float2 dy = (frostFingers(p + x.yx, tile.x, tile.y, u) - frostFingers(p - x.yx, tile.x, tile.y, u)) / 0.02;
  return float4(moved, (1.0 + dx.x) * (1.0 + dy.y) - dx.y * dy.x, 1.0);
}

/** The time the ink has run at an age of 0 to 1, and in y how much of it the dry edge missed. */
inline float2 frostRan(float age) {
  float whole = 2.5667 * (1.0 - exp(-3.6 * age));
  float t = clamp((age - 0.15) / 0.65, 0.0, 1.0);
  return float2(whole, t * t * t * (6.7108 + t * (-13.9163 + t * (10.7919 - 3.0213 * t))));
}

constant int FROST_STEPS = 10;

/** How much paler the ink is on a fibre, where it runs faster. */
constant float FROST_FIBRE = 1.7;

/** How fast ink runs around a place of the picture. */
inline float frostSmallPaper(float2 uv, texture2d<float> t1, sampler smp) {
  return t1.sample(smp, topUv((clamp(uv * FROST_SMALL, float2(0.5), FROST_SMALL - 0.5) + float2(0.0, FROST_TILES.y + 2.0)) / FROST_KEPT), level(0.0)).x;
}

/** Where a drop falls, in short sides from the middle, and its size. An upright
 *  picture has it nearer to the middle, and larger. */
inline float3 frostDropAt(float2 place, constant float4* u) {
  place = mix(float2(0.5), place, min(float2(0.6 * frame(u).x, 1.25 / frame(u).y), float2(1.0)));
  return float3(frostCentered(place, u), u[4].x * min(0.7 + 0.3 * frame(u).y, 1.25));
}

/** What ink `drop` leaves of the paper's light, as a logarithm. */
inline float3 frostStain(float2 p, float2 place, float drop, float age, float3 sheet, float3 core, float3 rim, float height, float speed, texture2d<float> t1, sampler smp, constant float4* u) {
  float there = ramp(age, 0.0, 0.01) - ramp(age, 0.48, 0.8);
  if (there <= 0.0) return float3(0.0);
  float3 at0 = frostDropAt(place, u);
  float size = at0.z / FROST_TANK;
  float2 away = (p - at0.xy) / FROST_TANK;
  float far = length(away);
  float2 time = frostRan(age);
  // Nothing has run farther than this.
  if (far > size * 1.9 + 0.17 * time.x) return float3(0.0);
  float2 way = away / max(far, 1e-5);
  float grown = 0.1 + 0.9 * ramp(age, 0.0, 0.05);
  float blur = 0.09 + 0.5 * u[4].w * u[4].w + 0.6 * (1.0 - grown) + texel(u) / at0.z;
  float3 seen = float3(0.0);
  float r = far * (1.0 - 0.09 * height);
  float before = 0.0;
  float pace_ = speed;
  // The four dyes, the slowest first: it is the first to arrive.
  int dye = 3;
  float was = -1.0;
  float rWas = r;
  for (int i = 0; i <= FROST_STEPS; i++) {
    // Always the same places on the way back, so nothing boils as time goes on.
    float at = i == 0 ? 0.0 : 2.45 * pow(float(i) / float(FROST_STEPS), 1.3);
    if (i > 0) {
      r *= exp(-(at - before) * pace_ / (1.0 + 9.0 * r * r));
      // In the wet middle all fibres carry alike, or one of them would cut the drop in two.
      pace_ = mix(0.85, frostSmallPaper((at0.xy + way * r * FROST_TANK) / frame(u) + 0.5, t1, smp), ramp(r, 0.2 * size, 1.1 * size));
    }
    float dry = 0.92 * (1.0 - ramp(1.0 - r / size, 0.02, 0.5)) * time.y;
    for (int k = 0; k < 4 && dye >= 0; k++) {
      float speedOf = dye == 0 ? 1.0 : dye == 1 ? 0.74 : dye == 2 ? 0.5 : 0.3;
      float open = time.x - dry - at / speedOf;
      if (open > 0.0 && i < FROST_STEPS) break;
      // Between the last two places.
      float part = 0.0;
      if (i > 0) {
        float dryWas = 0.92 * (1.0 - ramp(1.0 - rWas / size, 0.02, 0.5)) * time.y;
        float openWas = max(time.x - dryWas - before / speedOf, 0.0);
        part = clamp(openWas / max(openWas - open, 1e-5), 0.0, 1.0);
      }
      float r0 = mix(rWas, r, part);
      float2 q = way * r0 / size;
      float2 tile = (clamp(q / (2.0 * FROST_REACH) + 0.5, 0.01, 0.99) + float2(float(dye), drop)) * float2(0.25, 0.5) * FROST_TILES / FROST_KEPT;
      float3 finger = t1.sample(smp, topUv(tile), level(0.0)).xyz;
      q += finger.xy;
      float squeezed = r0 * r0 / max(far * far, 1e-6) * pow(mix(was < 0.0 ? speed : was, pace_, part) / speed, FROST_FIBRE)
        * (1.0 + 9.0 * far * far) / (1.0 + 9.0 * r0 * r0) * abs(finger.z);
      float deep = length(q) - grown;
      float density = mix(min(squeezed, 1.5), 0.16, 0.42 * ramp(-deep, 0.0, 0.6));
      float some = 9.0 * u[4].y * there * density * ramp(-deep - 0.15 * height, -blur, blur)
        * mix(1.6, 0.5, min(length(q), 1.0)) * (0.95 - 0.1 * height);
      seen += 0.5 * some * log(min(mix(rim, core, float(dye) / 3.0) / sheet, float3(1.0)));
      dye--;
    }
    if (dye < 0) break;
    before = at;
    was = pace_;
    rWas = r;
  }
  return seen;
}

inline float4 frostPassMain(float2 frag, texture2d<float> t0, texture2d<float> t1, sampler smp, constant float4* u) {
  float2 uv = frag / u[0].xy;
  float2 p = frostCentered(uv, u);
  float3 paper = t0.sample(smp, topUv(uv), level(0.0)).xyz;
  float loop = u[0].z / u[2].x;
  float3 sheet = palette(0.3, 5, u);
  float3 rim = palette(0.85, 5, u);
  float3 seen = frostStain(p, u[3].xy, 0.0, fract(loop + 0.18), sheet, palette(0.7, 5, u), rim, paper.y, paper.x, t1, smp, u)
    + frostStain(p, u[3].zw, 1.0, fract(loop + 0.83), sheet, palette(1.0, 5, u), rim, paper.y, paper.x, t1, smp, u);
  return present(sheet * paper.z * exp(seen), frag, u);
}

}  // namespace looped

fragment float4 canyon_first(
    LiveVOut in [[stage_in]], constant float4* u [[buffer(0)]]) {
  return looped::canyonPassFirst(gl_frag(in.pos, u[0].y), u);
}

fragment float4 canyon_bounce(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::canyonPassBounce(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 canyon_walls(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::canyonPassWalls(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 canyon_shape(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::canyonPassShape(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 canyon_main(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], texture2d<float> t1 [[texture(1)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::canyonPassMain(gl_frag(in.pos, u[0].y), t0, t1, smp, u);
}

fragment float4 cloudbank_bump(
    LiveVOut in [[stage_in]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassBump(gl_frag(in.pos, u[0].y), u);
}

fragment float4 cloudbank_mass(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassMass(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 cloudbank_volume(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], texture2d<float> t1 [[texture(1)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassVolume(gl_frag(in.pos, u[0].y), t0, t1, smp, u);
}

fragment float4 cloudbank_roof(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassRoof(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 cloudbank_shape(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassShape(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 cloudbank_look(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], texture2d<float> t1 [[texture(1)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassLook(gl_frag(in.pos, u[0].y), t0, t1, smp, u);
}

fragment float4 cloudbank_main(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::cloudbankPassMain(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 frost_paper(
    LiveVOut in [[stage_in]], constant float4* u [[buffer(0)]]) {
  return looped::frostPassPaper(gl_frag(in.pos, u[0].y), u);
}

fragment float4 frost_fingers(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::frostPassFingers(gl_frag(in.pos, u[0].y), t0, smp, u);
}

fragment float4 frost_main(
    LiveVOut in [[stage_in]], texture2d<float> t0 [[texture(0)]], texture2d<float> t1 [[texture(1)]], sampler smp [[sampler(0)]], constant float4* u [[buffer(0)]]) {
  return looped::frostPassMain(gl_frag(in.pos, u[0].y), t0, t1, smp, u);
}
