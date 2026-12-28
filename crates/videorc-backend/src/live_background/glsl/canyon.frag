// Canyon: a walk through a narrow slot of sandstone, with the sun on the far wall.
//
// - `u[3] = (where the way leads, across and up, 0 to 1; how far it is until
//   the walk repeats; haze)`.
// - Palette: 0 the sand, 0.35 the stone, 0.7 the sky, 1 the sun.
//
// The water cut a way that swings from side to side, more or less at each
// height, so both walls are a middle and a width for each height and depth.
// That never changes, and neither does the light: it is worked out once.
// `VIDEORC_PASS_FIRST` and twice `VIDEORC_PASS_BOUNCE` follow the light from
// wall to wall in a small map, and `VIDEORC_PASS_WALLS` keeps all that a frame
// reads in three stripes, one above the other: the middle, the width and the
// sun on both walls; the light on the left wall; and that on the right one.
// `VIDEORC_PASS_SHAPE` finds the walls roughly each frame, so that the last
// pass starts its steps right in front of them.
precision highp sampler2D;

const float HIGH = 4.0;
const vec3 SUN = vec3(-0.5, 1.0, 0.3);
const vec2 STRIPE = vec2(512.0, 256.0);

float bay() { return u[3].z; }

/** The middle of the way at a height and depth. */
float middle(float y, float z) {
  float a = TAU * z / bay() + 2.83;
  return min(0.25 * bay(), 1.0)
    * (0.62 * sin(a + 0.5 * y) + 0.3 * sin(2.0 * a - 1.1 * y + 1.0) + 0.13 * sin(3.0 * a + 2.3 * y + 0.7 * sin(1.7 * y + a)));
}

float width(float y, float z) {
  float a = TAU * z / bay() + 2.83;
  return 0.6 - 0.07 * y + 0.17 * sin(2.0 * a + 1.9 * y + 2.0) + 0.1 * sin(3.0 * a - 3.3 * y) + 0.05 * sin(5.0 * a + 5.7 * y);
}

/** How deep a place is in the stone; less than 0 between the walls. */
float inStone(vec3 p) { return abs(p.x - middle(p.y, p.z)) - width(p.y, p.z); }

vec3 skyLight() { return 5.0 * palette(0.7); }

/** How much of the sun gets to a place. */
float sunAt(vec3 p) {
  float open = 1.0;
  for (int i = 1; i < 24; i++) {
    float up = (HIGH - p.y) * pow(float(i) / 24.0, 1.5);
    open = min(open, 0.5 - inStone(p + up * SUN) / (0.12 * up + 0.02));
  }
  return clamp(open, 0.0, 1.0);
}

#if defined(VIDEORC_PASS_FIRST) || defined(VIDEORC_PASS_BOUNCE)

const int RAYS = 220;

/** The way out of the wall that a ray meets, and how far that is. No way out: the open sky. */
vec4 meet(vec3 o, vec3 d) {
  float t = 0.004;
  float before = t;
  float last = d.y < 0.0 ? -o.y / d.y : (HIGH - o.y) / max(d.y, 1e-4);
  float back = 0.0;
  for (int i = 0; i < 70; i++) {
    float deep = inStone(o + d * t);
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
      return vec4(0.0, d.y < 0.0 ? 1.0 : 0.0, 0.0, last);
    } else {
      before = t;
      t = min(t + max(-0.5 * deep, 0.01 * (1.0 + t)), last);
    }
  }
  vec3 p = o + d * before;
  vec2 e = vec2(0.004, 0.0);
  vec3 n = -vec3(inStone(p + e.xyy) - inStone(p - e.xyy), inStone(p + e.yxy) - inStone(p - e.yxy),
    inStone(p + e.yyx) - inStone(p - e.yyx));
  return vec4(normalize(n), before);
}

/** The place on the wall that a texel of the map stands for, and which way it looks. */
void placeOf(vec2 frag, out vec3 p, out vec3 n) {
  vec2 uv = frag / u[0].xy;
  float y = max(fract(2.0 * uv.x), 0.02) * HIGH;
  float z = uv.y * bay();
  vec3 d = vec3(uv.x < 0.5 ? -1.0 : 1.0, 0.0, 0.0);
  p = vec3(middle(y, z), y, z);
  vec4 hit = meet(p, d);
  n = dot(hit.xyz, hit.xyz) == 0.0 ? -d : hit.xyz;
  p += d * hit.w + n * 0.004;
}

/** Ray `i` of all that leave a wall, turned by `own`. */
vec3 ray(int i, vec3 n, float own) {
  vec3 a = normalize(cross(n, vec3(0.31, 0.2, 0.93)));
  vec3 b = cross(n, a);
  float r = (float(i) + 0.5) / float(RAYS);
  float turned = float(i) * 2.399963 + own;
  return n * sqrt(1.0 - r) + sqrt(r) * (a * cos(turned) + b * sin(turned));
}

#if defined(VIDEORC_PASS_FIRST)

/** The light straight from the sky, and in w how much of the sun. */
void main() {
  vec3 p;
  vec3 n;
  placeOf(gl_FragCoord.xy, p, n);
  float own = TAU * random1(hash(uvec2(gl_FragCoord.xy)));
  float sum = 0.0;
  for (int i = 0; i < RAYS; i++) {
    vec4 hit = meet(p, ray(i, n, own));
    if (dot(hit.xyz, hit.xyz) == 0.0) sum += 1.0;
  }
  outColor = vec4(sum / float(RAYS) * skyLight(), sunAt(p));
}

#else

uniform sampler2D t0;

/** What a wall or the sand at `q` sends on: the light it got, and the sun. */
vec3 sentOn(vec3 q, vec3 n) {
  vec4 light = textureLod(t0, vec2(clamp(q.y / HIGH, 0.02, 0.98) * 0.5 + (q.x < middle(q.y, q.z) ? 0.0 : 0.5), fract(q.z / bay())), 0.0);
  vec3 ground = n.y > 0.9 && q.y < 0.01 ? paletteStart() : palette(0.35);
  return ground * (light.rgb + 16.0 * paletteEnd() * max(dot(n, normalize(SUN)), 0.0) * light.w);
}

/** The light from the sky and from the walls around. */
void main() {
  vec3 p;
  vec3 n;
  placeOf(gl_FragCoord.xy, p, n);
  float own = TAU * random1(hash(uvec2(gl_FragCoord.xy)));
  vec3 sum = vec3(0.0);
  for (int i = 0; i < RAYS; i++) {
    vec3 d = ray(i, n, own);
    vec4 hit = meet(p, d);
    if (dot(hit.xyz, hit.xyz) == 0.0) {
      sum += skyLight();
    } else {
      sum += sentOn(p + d * hit.w, hit.xyz);
    }
  }
  outColor = vec4(sum / float(RAYS), sunAt(p));
}

#endif

#elif defined(VIDEORC_PASS_WALLS)

uniform sampler2D t0;

/** The light on a wall, a little softened. `side`: 0 left, 1 right. */
vec3 softLight(float side, float y, float z) {
  vec2 off = 0.8 / u[4].xy;
  vec3 sum = vec3(0.0);
  for (int i = 0; i < 4; i++) {
    vec2 at = vec2(clamp(y / HIGH, 0.02, 0.98) * 0.5, z) + off * (vec2(float(i & 1), float(i >> 1)) * 2.0 - 1.0);
    sum += 0.25 * textureLod(t0, vec2(clamp(at.x, 0.5 / u[4].x, 0.5 - 0.5 / u[4].x) + 0.5 * side, fract(at.y)), 0.0).rgb;
  }
  return sum;
}

void main() {
  vec2 at = floor(gl_FragCoord.xy);
  float stripe = floor(at.y / STRIPE.y);
  float z = at.x / (STRIPE.x - 1.0);
  float y = (at.y - stripe * STRIPE.y) / (STRIPE.y - 1.0) * HIGH;
  if (stripe > 0.5) {
    outColor = vec4(softLight(stripe - 1.0, y, z), 1.0);
    return;
  }
  float wide = width(y, z * bay());
  float center = middle(y, z * bay());
  outColor = vec4(center, wide, sunAt(vec3(center - wide + 0.004, y, z * bay())), sunAt(vec3(center + wide - 0.004, y, z * bay())));
}

#else

uniform sampler2D t0;
uniform sampler2D t1;

vec4 fromMap(float which, float y, float z) {
  vec2 at = vec2(fract(z / bay()), clamp(y / HIGH, 0.0, 1.0)) * (STRIPE - 1.0) + 0.5;
  return textureLod(t0, (at + vec2(0.0, which * STRIPE.y)) / (STRIPE * vec2(1.0, 3.0)), 0.0);
}

/** As `inStone`, out of the map. */
float deepAt(vec3 p) {
  vec2 wall = fromMap(0.0, p.y, p.z).xy;
  return abs(p.x - wall.x) - wall.y;
}

float lens() { return mix(0.55, 0.8, ramp(frame().y, 1.0, 1.6)); }

void look(vec2 uv, out vec3 eye, out vec3 aim) {
  float walked = u[0].z / u[2].x * bay();
  eye = vec3(middle(1.1, walked), 1.1, walked);
  aim = vec3((uv - u[3].xy) * frame() / lens(), 1.0);
  aim.x += (middle(1.1, walked + 2.5) - eye.x) / 2.5;
}

#if defined(VIDEORC_PASS_SHAPE)

/** How near the walls are: 1 / the distance, a little too near. */
void main() {
  vec3 eye;
  vec3 aim;
  look(gl_FragCoord.xy / u[0].xy, eye, aim);
  float t = 0.004;
  float last = aim.y < 0.0 ? -eye.y / aim.y : (HIGH - eye.y) / max(aim.y, 1e-4);
  float before = t;
  for (int i = 0; i < 60; i++) {
    float deep = deepAt(eye + aim * t);
    if (deep > 0.0 || t >= last) break;
    before = t;
    t = min(t + max(-0.5 * deep, 0.012 * (1.0 + t)), last);
  }
  outColor = vec4(1.0 / max(before, 0.01), 0.0, 0.0, 1.0);
}

#else

const int STEPS = 56;

/** Two noises of several sizes on a wall that repeats. `q.x` counts bays, `many` cells in each unit. */
vec2 cloud(vec2 q, vec2 many, int sizes, float gain, uint seed, vec2 print) {
  vec2 sum = vec2(0.0);
  float weight = 1.0;
  float all = 0.0;
  for (int i = 0; i < sizes; i++) {
    float seen = detailFade(max(print.x * many.x / bay(), print.y * many.y));
    if (seen > 0.0) {
      vec2 p = q * many;
      vec2 cell = floor(p);
      vec2 f = p - cell;
      vec2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
      vec2 part = vec2(0.0);
      for (int k = 0; k < 4; k++) {
        vec2 c = vec2(float(k & 1), float(k >> 1));
        vec2 m = mix(1.0 - w, w, c);
        uint bits = hashCell(vec2(mod(cell.x + c.x, many.x), cell.y + c.y), seed);
        part += m.x * m.y * vec2(dot(random2(bits) * 2.0 - 1.0, f - c), dot(random2(hash(uvec2(bits, 7u))) * 2.0 - 1.0, f - c));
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
vec3 seen(vec3 p, vec3 d, float far) {
  float loop = TAU * (p.z - far) / bay();
  vec4 wall = fromMap(0.0, p.y, p.z);
  float aside = p.x - wall.x;
  bool sand = p.y < 0.004;
  vec2 e = vec2(bay() / STRIPE.x, HIGH / STRIPE.y);
  vec3 n = vec3(0.0, 1.0, 0.0);
  if (!sand) {
    vec2 up = fromMap(0.0, p.y + e.y, p.z).xy - fromMap(0.0, p.y - e.y, p.z).xy;
    vec2 on = fromMap(0.0, p.y, p.z + e.x).xy - fromMap(0.0, p.y, p.z - e.x).xy;
    float side = aside < 0.0 ? -1.0 : 1.0;
    n = normalize(vec3(-side, (side * up.x + up.y) / (2.0 * e.y), (side * on.x + on.y) / (2.0 * e.x)));
  }
  vec3 way = normalize(d);
  float size = far * texel() / lens();
  // The lens looks at what is some way off: the wall beside it is a little out of focus.
  vec2 print = vec2(size / max(abs(dot(way, n)), 0.02), size) + 0.0025 * max(1.0 - 0.4 * far, 0.0);
  // The sand has the light of both walls.
  float right = sand ? ramp(aside, -0.6, 0.6) : step(0.0, aside);
  vec3 light = vec3(0.0);
  if (right < 1.0) light += (1.0 - right) * fromMap(1.0, p.y, p.z).rgb;
  if (right > 0.0) light += right * fromMap(2.0, p.y, p.z).rgb;
  float open = sand ? sunAt(p) : aside < 0.0 ? wall.z : wall.w;
  vec2 q = vec2(p.z / bay(), sand ? p.x : p.y);
  float focus = ramp(cos(loop - 0.4), 0.9, 0.2);
  if (sand) {
    vec2 drift = cloud(q, vec2(28.0, 5.0), 4, 0.85, seedOf(1u), print);
    vec2 grit = cloud(q, vec2(294.0, 95.0), 2, 0.9, seedOf(4u), print);
    vec3 sun = 16.0 * paletteEnd() * max(dot(normalize(vec3(0.5 * drift.x, 1.0, 0.5 * drift.y)), normalize(SUN)), 0.0) * open;
    return paletteStart() * (1.0 + 0.7 * drift.x + 0.95 * focus * grit.y) * (3.0 * light + sun);
  }
  vec3 sun = 16.0 * paletteEnd() * max(dot(n, normalize(SUN)), 0.0) * open;
  vec2 drift = cloud(q, vec2(4.0, 1.3), 4, 0.6, seedOf(1u), print);
  vec2 grit = cloud(q, vec2(300.0, 44.0), 3, 0.9, seedOf(4u), print);
  float a = TAU * p.z / bay();
  // Sand that the wind laid in beds: each has its thickness, its tilt and how hard it is.
  float bed = 2.6 * (p.y + 0.16 * sin(4.3 * p.y) + 0.1 * p.x + 0.12 * sin(a + 1.0) + 0.14 * drift.x);
  float cell = floor(bed);
  float in_ = bed - cell;
  vec3 own = random3(hashCell(vec2(cell, 0.0), seedOf(2u)));
  float thin = (in_ + (own.x - 0.5) * 1.4 * sin(a + 6.28 * own.y)) * mix(7.0, 22.0, own.z);
  float leaf = floor(thin);
  float at = thin - leaf;
  vec3 one = random3(hashCell(vec2(leaf, cell), seedOf(3u)));
  // In the narrow bend the nearest layers blend together.
  float relief = 1.0 - 0.86 * ramp(-sin(loop), 0.0, 0.65) * ramp(far, 2.3, 0.4);
  float worn = ramp(drift.y, -0.22, 0.26);
  float fine = detailFade(print.y * 2.6 * mix(7.0, 22.0, own.z)) * (0.15 + worn) * relief;
  // A hard one stands out: light on its upper edge and shade under it.
  float ledge = fine * (one.x - 0.5) * (exp(-9.0 * at) - exp(-9.0 * (1.0 - at)))
    + 1.2 * relief * (0.3 + worn) * (own.z - 0.5) * (exp(-16.0 * in_) - exp(-16.0 * (1.0 - in_)));
  light += sun * (1.0 + 0.7 * ledge);
  vec3 stone = palette(0.35) * (mix(1.0, 0.86 + 0.28 * own.y, relief) + 0.22 * fine * (one.y - 0.5) + 0.3 * grit.x) * (1.0 + 0.4 * ledge);
  // The near wall is in the shade and only has the blue of the sky.
  float warm = (1.0 - exp(-0.4 * far)) * (aside > 0.0 ? 0.75 : 1.0);
  // The sand lights the foot of the walls.
  light *= (1.0 + 0.9 * exp(-1.6 * p.y)) * (0.4 + 0.6 * ramp(far, 0.3, 3.2));
  return stone * mix((0.6 * dot(light, vec3(0.2126, 0.7152, 0.0722)) + 0.04) * palette(0.7), 2.5 * light, warm);
}

/** The same with the haze before it. `up`: it left through the top. */
vec3 hazed(vec3 eye, vec3 aim, float far, bool up) {
  vec3 light = up ? skyLight() : seen(eye + aim * far, aim, far);
  return mix(1.2 * palette(0.7), light, exp(-pow(far * 0.16 * u[3].w, 1.5)));
}

void main() {
  vec2 uv = gl_FragCoord.xy / u[0].xy;
  vec3 eye;
  vec3 aim;
  look(uv, eye, aim);
  // The nearest that the rough pass found around this pixel.
  vec2 e = 4.0 / u[0].xy;
  float near = max(textureLod(t1, uv, 0.0).x, max(max(textureLod(t1, uv + e, 0.0).x, textureLod(t1, uv - e, 0.0).x),
    max(textureLod(t1, uv + vec2(e.x, -e.y), 0.0).x, textureLod(t1, uv + vec2(-e.x, e.y), 0.0).x)));
  float t = 0.96 / near;
  float last = aim.y < 0.0 ? -eye.y / aim.y : (HIGH - eye.y) / max(aim.y, 1e-4);
  float before = t;
  float size = texel() / lens();
  float was = -1.0;
  float rim = 0.0;
  float cover = 0.0;
  bool out_ = false;
  for (int i = 0; i < STEPS; i++) {
    // The wall begins half a pixel deep, so that an edge can cover any part of a pixel.
    float deep = deepAt(eye + aim * t) - 0.5 * size * t;
    if (deep > 0.0) {
      // Back to the face, between the last two places, until they are close to each other.
      for (int k = 0; k < 8 && t - before > 0.3 * size * t; k++) {
        float at = mix(before, t, clamp(was / (was - deep), 0.05, 0.95));
        float there = deepAt(eye + aim * at) - 0.5 * size * at;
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
  vec3 light = hazed(eye, aim, t, out_);
  if (cover > 0.02 && t - rim > 0.1 * rim) light = mix(light, hazed(eye, aim, rim, false), cover);
  present(1.0 - exp(-0.9 * light));
}

#endif
#endif
