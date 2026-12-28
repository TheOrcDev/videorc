// Cloudbank: under a heavy layer of cloud, with a low sun that lights its edges.
//
// - `u[3] = (where the lightest place under the cloud is, across and up, 0 to 1;
//   how large the clouds are; how rough their billows are)`.
// - `u[4] = (the sun, across and up, 0 to 1; how much it stands behind; haze)`.
// - Palette: 0 the shade, 0.35 the air in the light, 0.7 the dull air, 1 the sun.
//
// The cloud never changes its shape, only its place, so all of that is worked
// out once. `VIDEORC_PASS_BUMP` makes round billows, `VIDEORC_PASS_MASS` the
// large masses, and `VIDEORC_PASS_VOLUME` how much cloud the light has to
// cross. `VIDEORC_PASS_ROOF` then looks at the layer from below on three
// slants, for the left, the middle and the right of the picture, and keeps how
// deep it hangs there and its light. A frame walks to that surface and never
// into the cloud: `VIDEORC_PASS_SHAPE` finds it roughly, `VIDEORC_PASS_LOOK`
// exactly, with one read for each step, and the last pass smooths the stairs
// on its edges.
//
// Billows from the distance to the nearest of many points: Steven Worley, "A
// Cellular Texture Basis Function", SIGGRAPH 1996. Long steps where nothing is
// near: John C. Hart, "Sphere Tracing", The Visual Computer 12, 1996. Light
// that bounces as light that crosses less cloud: Magnus Wrenninge and others,
// "Oz: The Great and Volumetric", SIGGRAPH 2013.
precision highp sampler2D;

const float LENS = 1.7;
/** The shape's floors: this wide and deep seen from above, so many of them, in 8 columns. */
const float FLOOR = 64.0;
const float FLOORS = 32.0;
/** All of them in one picture. */
const vec2 BODY = vec2(512.0, 256.0);
/** The picture that a frame reads: the shape, the light in it and the billows. */
const vec2 VOLUME = vec2(1536.0, 512.0);

float eyeLine() { return u[3].y; }
vec3 lookOf(vec2 uv) { return normalize(vec3((uv - vec2(0.5, eyeLine())) * frame(), LENS)); }
vec3 sunWay() {
  vec2 at = (u[4].xy - vec2(0.5, eyeLine())) * frame();
  return normalize(vec3(at.x, min(at.y, 0.12), mix(-0.6, LENS, u[4].z)));
}

/** A place in the body, 2 wide, 1 high and 2 deep, as a texel and a floor. */
vec3 spot(vec3 p) {
  vec2 across = p.xz * 0.5 + 0.5;
  across -= floor(across);
  return vec3(0.5 + min(across, vec2(0.9999)) * (FLOOR - 1.0), (FLOORS - 1.0) * clamp(p.y, 0.0, 0.9999));
}

/** Each texel holds two floors in a row, so one read is enough. */
vec2 inFloors(sampler2D from, vec3 at, float tile, vec2 corner, vec2 all) {
  float low = floor(at.z);
  vec4 two = textureLod(from, (corner + at.xy + vec2(mod(low, 8.0), floor(low / 8.0)) * tile) / all, 0.0);
  return mix(two.xz, two.yw, at.z - low);
}

/** The place in the body that a texel of the floors stands for. */
vec3 placeOf(vec2 at) {
  vec2 tile = floor(at / FLOOR);
  vec2 across = (at - tile * FLOOR) / (FLOOR - 1.0) * 2.0 - 1.0;
  return vec3(across.x, (tile.x + tile.y * 8.0) / (FLOORS - 1.0), across.y);
}

/** The map: three of them side by side, as seen from the left, the middle and the right, each in three sizes. */
const vec2 ROOF = vec2(3072.0, 768.0);
/** A size's corner, and how many texels it is across and deep. */
vec4 leafOf(float level) {
  return level < 0.5 ? vec4(0.0, 0.0, 1024.0, 512.0) : level < 1.5 ? vec4(0.0, 512.0, 512.0, 256.0) : vec4(512.0, 512.0, 256.0, 256.0);
}

/** The shape of the whole picture; `frame()` is that of the drawing, and a map has another one. */
vec2 view() { return u[1].xy / min(u[1].x, u[1].y); }

/** The slant of the maps. A look that is steeper or flatter than its map meets a little of what a map can't hold. */
float slant() { return 0.7 * LENS / ((1.0 - eyeLine()) * view().y); }

/** Which way map 0, 1 or 2 looks: so far to the side for each step ahead, near the middle of its third of the picture. */
float sideways(float side) { return (side - 1.0) * 0.3 * view().x / LENS; }

#if defined(VIDEORC_PASS_BUMP) || defined(VIDEORC_PASS_MASS) || defined(VIDEORC_PASS_VOLUME) || defined(VIDEORC_PASS_ROOF) || defined(VIDEORC_PASS_SHAPE) || defined(VIDEORC_PASS_LOOK)
#if defined(VIDEORC_PASS_BUMP)

/**
 * Round billows: 1 on a point, falling with the square of the distance to it. A
 * block of `many` cells on each side has one point in every cell and repeats.
 * The nearest point is in the place's own cell or one that touches it.
 */
float cells(vec3 p, float many, uint seed) {
  vec3 place = p * many;
  vec3 first = floor(place) - 1.0;
  float height = 0.0;
  for (int floor_ = 0; floor_ < 3; floor_++) {
    for (int row = 0; row < 3; row++) {
      for (int column = 0; column < 3; column++) {
        vec3 home = first + vec3(float(column), float(row), float(floor_));
        vec3 same = mod(home, many);
        vec3 point_ = home + random3(hashCell(same.xy + same.z * 37.0, seed));
        float away = distance(place, point_);
        height = max(height, 1.0 - away * away);
      }
    }
  }
  return height;
}

vec2 bumpsAt(vec3 p) {
  return vec2(0.58 * cells(p, 4.0, 1u) + 0.28 * cells(p, 8.0, 2u) + 0.14 * cells(p, 16.0, 3u),
    0.6 * cells(p, 3.0, 4u) + 0.4 * cells(p, 6.0, 5u));
}

void main() {
  vec2 at = floor(gl_FragCoord.xy);
  vec2 tile = floor(at / 64.0);
  vec2 across = (at - tile * 64.0 - 0.5) / 62.0;
  vec3 p = vec3(across.x, (tile.x + tile.y * 8.0) / 64.0, across.y);
  outColor = vec4(bumpsAt(p), bumpsAt(p + vec3(0.0, 1.0 / 64.0, 0.0))).xzyw;
}

#else

uniform sampler2D t0;
uniform sampler2D t1;

/** The billows, 0 in the creases and 1 on top, and in y soft lumps. They repeat every 1. */
vec2 bumps(sampler2D from, vec3 p, vec2 corner, vec2 all) {
  p -= floor(p);
  return inFloors(from, vec3(1.0 + 62.0 * p.xz, 64.0 * p.y), 64.0, corner, all);
}

#if defined(VIDEORC_PASS_MASS)

vec2 rawBump(vec3 p) { return bumps(t0, p, vec2(0.0), vec2(512.0)); }

/**
 * Two distances as one, without a crease. Closer to each other than `reach`,
 * the smaller one is lowered by `reach * (u^2 + u^3) / 10`, where `u` falls from
 * 1 at the crease to 0 at `reach`. Its slope is a half at the crease, so what
 * comes from both sides meets there in one direction, and 0 at the far end.
 */
float joined(float a, float b, float reach) {
  float u = 1.0 - min(abs(b - a) / reach, 1.0);
  float lowered = 0.1 * reach * u * u * (1.0 + u);
  return min(a, b) - lowered;
}

/** Balls over balls: a column, and on each of its balls some smaller ones. */
float tower(vec3 p, float wide, float tall, uint seed, float far) {
  for (int i = 0; i < 5; i++) {
    vec3 a = random3(hashCell(vec2(float(i), 0.0), seed)) - 0.5;
    float up = float(i) / 4.0;
    float r = wide * (1.0 - 0.45 * up) * (1.0 + 0.4 * a.z);
    vec3 c = vec3(0.7 * wide * a.x + 0.12 * tall * up, 0.25 * wide + tall * up, 0.7 * wide * a.y);
    float body = length(p - c) - r;
    if (body < far + r) {
      far = joined(far, body, 0.5 * r);
      for (int j = 0; j < 7; j++) {
        vec3 b = random3(hashCell(vec2(float(j), float(i + 1)), seed));
        vec3 way = normalize(vec3(b.x - 0.5, 0.7 * b.y - 0.15, b.z - 0.5));
        float small = r * (0.3 + 0.3 * fract(b.y * 7.0));
        far = joined(far, length(p - c - way * r) - small, 0.375 * small);
      }
    }
  }
  return far;
}

/** How far outside the cloud, and in y how rough it is there. */
vec2 massAt(vec3 p) {
  vec3 q = p * 0.5 + 3.7 * random3(seedOf(3u));
  float far = 9.0;
  float rough = 0.5 + 0.7 * ramp(rawBump(q + 0.2).y, 0.45, 0.8);
  vec2 cell = floor((p.xz + 1.0) * 2.5);
  for (int i = 0; i < 9; i++) {
    vec2 near = cell + vec2(float(i % 3), float(i / 3)) - 1.0;
    vec2 same = mod(near, 5.0);
    vec3 a = random3(hashCell(same, seedOf(1u)));
    vec2 foot = (near + 0.15 + 0.7 * a.xy) * 0.4 - 1.0;
    far = tower(p - vec3(foot.x, 0.12, foot.y), 0.12 + 0.1 * a.z, 0.45 * a.y * a.y * a.y,
      hash(uvec2(same) + seedOf(2u)), far);
  }
  far = joined(far, p.y - 0.2, 0.15);
  return vec2(far - 0.12 * (rawBump(q).x - 0.5) - 0.07 * rough * (rawBump(q * 2.0 + 0.4).x - 0.5),
    rough * (0.4 + 0.6 * ramp(p.y, 0.15, 0.5)));
}

void main() {
  vec3 p = placeOf(floor(gl_FragCoord.xy));
  outColor = vec4(massAt(p), massAt(p + vec3(0.0, 1.0 / (FLOORS - 1.0), 0.0))).xzyw;
}

#elif defined(VIDEORC_PASS_VOLUME)

/** How much cloud there is that way. */
float crossed(vec3 p, vec3 way, float t, float pace) {
  float sum = 0.0;
  for (int i = 0; i < 14; i++) {
    vec3 q = p + way * t;
    if (q.y < 1.0) {
      sum += ramp(inFloors(t0, spot(q), FLOOR, vec2(0.0), BODY).x, 0.02, -0.06) * pace
        * clamp(q.y / pace + 0.5, 0.0, 1.0);
    }
    t += pace;
    pace *= 1.13;
  }
  return sum;
}

/** The part of the sky that is seen from there. */
float open(vec3 p) {
  float sum = exp(-7.0 * crossed(p, vec3(0.0, 1.0, 0.0), 0.04, 0.03));
  for (int i = 0; i < 5; i++) {
    float turn = 1.2566 * float(i);
    sum += exp(-7.0 * crossed(p, vec3(0.8 * cos(turn), 0.6, 0.8 * sin(turn)), 0.04, 0.03));
  }
  return sum / 6.0;
}

void main() {
  vec2 at = floor(gl_FragCoord.xy);
  if (at.x < BODY.x) {
    outColor = at.y < BODY.y ? textureLod(t0, (at + 0.5) / BODY, 0.0) : vec4(0.0);
    return;
  }
  at.x -= BODY.x;
  if (at.x >= BODY.x) {
    at.x -= BODY.x;
    outColor = textureLod(t1, (at + 0.5) / 512.0, 0.0);
    return;
  }
  vec3 p = placeOf(at);
  vec3 after = p + vec3(0.0, 1.0 / (FLOORS - 1.0), 0.0);
  // The layer is kept upside down: its towers hang from the sky.
  vec3 way = sunWay() * vec3(1.0, -1.0, 1.0);
  outColor = vec4(crossed(p, way, 0.05, 0.02), crossed(after, way, 0.05, 0.02), open(p), open(after));
}

#elif defined(VIDEORC_PASS_ROOF)

vec2 mass(vec3 p) { return inFloors(t0, spot(p), FLOOR, vec2(0.0), VOLUME); }
vec2 bump(vec3 p) { return bumps(t0, p, vec2(2.0 * BODY.x, 0.0), VOLUME); }
/** How much cloud the sun has to cross to a place, and how much sky it sees. */
vec2 lamp(vec3 p) { return inFloors(t0, spot(p), FLOOR, vec2(BODY.x, 0.0), VOLUME); }

/** How far outside the cloud a place is with its billows on it, how high on a
 *  billow, and in z the first without them. */
vec3 outside(vec3 p, float wide) {
  vec2 two = mass(p);
  float far = min(two.x, p.y - 0.02);
  float high = 0.5;
  float rough = u[3].w * two.y;
  if (far < 0.16) {
    // The small ones rise faster.
    high = mix(0.5, bump(p * 2.0).x, detailFade(30.0 * wide));
    far -= 0.33 * rough * (high - 0.5) * ramp(far, 0.16, 0.0);
    if (far < 0.05 && wide < 0.006) {
      float fine = (bump(p * 7.0).x - 0.5) * detailFade(60.0 * wide);
      far -= 0.12 * rough * fine * ramp(far, 0.05, 0.0);
      high += 0.4 * fine;
    }
  }
  return vec3(far, high, two.x);
}

/** The first of the cloud that a slanted look from above meets, and its light. */
void main() {
  vec2 at = floor(gl_FragCoord.xy);
  float side = floor(at.x / 1024.0);
  at.x -= side * 1024.0;
  float level = at.y < 512.0 ? 0.0 : at.x < 512.0 ? 1.0 : 2.0;
  vec4 leaf = leafOf(level);
  at -= leaf.xy;
  if (at.x >= leaf.z) {
    outColor = vec4(0.0);
    return;
  }
  vec2 across = at / (leaf.zw - 1.0) * 2.0 - 1.0;
  float wide = 0.4 * 2.0 / leaf.z;
  vec3 way = vec3(sideways(side) * slant(), -1.0, slant());
  float pace = 1.0 / length(way);
  vec3 p = vec3(across.x, 1.0, across.y - slant());
  float down = 0.0;
  float before = 0.0;
  float was = 1.0;
  vec3 found = vec3(1.0);
  for (int i = 0; i < 160; i++) {
    found = outside(p + way * down, wide);
    if (found.x < 0.0) break;
    was = found.x;
    before = down;
    down += max(0.6 * found.x, 0.0015) * pace;
  }
  for (int i = 0; i < 6; i++) {
    float mid = 0.5 * (before + down);
    if (outside(p + way * mid, wide).x < 0.0) down = mid; else before = mid;
  }
  p += way * down;
  float high = p.y;
  // The light a little inside, where the eye gets it from.
  p += way * pace * 0.006;
  found = outside(p, wide);
  vec2 sunAt = (u[4].xy - vec2(0.5, eyeLine())) * view();
  vec3 sun = normalize(vec3(sunAt.x, -min(sunAt.y, 0.12), mix(-0.6, LENS, u[4].z)));
  vec2 lit = lamp(p);
  float near = 0.02 * ramp(outside(p + sun * 0.015, wide).x, 0.01, -0.02)
    + 0.03 * ramp(outside(p + sun * 0.045, wide).x, 0.01, -0.03);
  float deep = 120.0 * (lit.x + near);
  // What looks up and to the eye gets the light of the sky: that shapes the shade.
  float fill = clamp(0.5 + 2.2 * (mass(p + vec3(-0.09, 0.15, -0.13)).x - found.z), 0.0, 1.0);
  float crease = mix(0.7, ramp(found.y, 0.2, 0.75), 0.25 + 0.75 * exp(-0.2 * deep));
  outColor = vec4(high, min(deep, 60.0), mix(0.6, 1.3, fill) * mix(0.75, 1.0, crease),
    (0.36 + 0.64 * lit.y) * mix(0.5, 1.1, crease) * mix(0.45, 1.45, fill));
}

#else

float scatter(float facing, float forward) {
  float even = 1.0 + forward * (forward - 2.0 * facing);
  return (1.0 - forward * forward) / (even * sqrt(even));
}

/** The dull air under the cloud: light only where the sun comes in, and rain. */
vec3 air(vec3 look, vec3 sun) {
  float near = 1.0 - dot(look, sun);
  vec2 side = look.xy / look.z;
  float turn = loopTurn();
  float fall = side.x + 0.35 * side.y;
  float rain = 0.5 + 0.2 * sin(11.0 * fall + 2.0 * sin(4.3 * fall + turn)) + 0.13 * sin(27.0 * fall + 3.0 * sin(7.1 * fall - turn));
  vec3 light = mix(palette(0.7), palette(0.35),
    exp(-7.0 * (1.0 - dot(normalize(look.xz), normalize(sun.xz)))) * clamp(1.25 - 0.7 * rain, 0.0, 1.0));
  light *= 1.0 - 0.3 * rain * exp(-9.0 * max(look.y, 0.0));
  return light + (1.0 - light) * paletteEnd() * (0.2 * exp(-14.0 * near) + 0.8 * exp(-70.0 * near)) * u[4].z;
}

/** From a place under the layer to the light spot that was asked for. */
vec2 fromSpot(vec2 at, float far) { return at - vec2((u[3].x - 0.5) * frame().x * far / LENS, far); }

/** The map for a look. */
float sideOf(vec3 look) { return clamp(floor(1.5 + 3.0 * look.x / look.z * LENS / view().x), 0.0, 2.0); }

/** So far away the haze has swallowed the cloud. */
const float GONE = 14.0;

/** The eye under the layer; the layer is kept upside down, so it looks down on it. */
struct Walk {
  vec3 look;
  float tall;
  vec2 eye;
  /** The map for this look, and how far the look goes aside and ahead on it for each step down. */
  float side;
  vec2 lean;
  /** How far the wind has carried the cloud: once over its map in a loop. */
  float wind;
  float start;
  float end;
};

Walk walkOf(vec2 uv) {
  Walk walk;
  walk.look = lookOf(uv) * vec3(1.0, -1.0, 1.0);
  walk.tall = 1.1 + 0.3 * frame().y * frame().y / u[3].z;
  walk.eye = 60.0 * random2(seedOf(7u));
  walk.side = sideOf(walk.look);
  walk.lean = vec2(sideways(walk.side), 1.0) * slant();
  walk.wind = 2.0 * u[0].z / u[2].x;
  float down = min(walk.look.y, -0.003);
  walk.start = max((1.0 - walk.tall) / down, 0.05);
  walk.end = min(walk.tall / -down, GONE);
  return walk;
}

/** A wave as `sin`, out of two parabolas: a frame needs six for each step. */
vec3 wave(vec3 x) {
  x = fract(x / TAU) - 0.5;
  return x * (16.0 * abs(x) - 8.0);
}

/** A place `t` along the walk, on the map and in y as it is. */
vec3 bodyAt(Walk walk, float t) {
  vec3 at = vec3(walk.eye.x, walk.tall, walk.eye.y) + walk.look * t;
  // The layer hangs lower here and there, and its large masses swell and shrink to the sides. Swelling up and down
  // would tilt the looks out of what the slanted map can hold.
  vec3 low = wave(vec3(at.x * 0.83, at.z * 0.31 + 0.7 * at.x, at.z * 0.47 - 0.9 * at.x));
  vec2 swell = 0.02 * wave(vec3(5.0 * at.y + loopTurn(), 5.0 * at.x + loopTurn() + 4.0, 0.0)).xy;
  float y = at.y + 0.05 * (low.x + low.y + low.z + 0.3);
  return vec3(at.x + swell.x - walk.lean.x * (1.0 - y), y, at.z + swell.y + walk.wind + walk.lean.y * y);
}

/** A size of a look's map on the picture: its corner and its extent. */
vec4 pageOf(float level, float side) {
  vec4 leaf = leafOf(level);
  return vec4(leaf.xy + vec2(1024.0 * side, 0.0) + 0.5, leaf.zw - 1.0) / ROOF.xyxy;
}

vec4 roof(vec3 p, vec4 page) {
  return textureLod(t0, page.xy + min(fract(p.xz * 0.5 + 0.5), vec2(0.9999)) * page.zw, 0.0);
}

/** How fast a look can come nearer to the cloud, for each step along it. */
float hurry(Walk walk) {
  return -walk.look.y + 2.0 * abs(walk.look.x + walk.lean.x * walk.look.y) + abs(walk.look.z + walk.lean.y * walk.look.y);
}

/** Steps grow with the distance, faster and faster: the haze hides what they miss. */
float stepOut(float t) { return 0.0001 * t * t * t; }

#if defined(VIDEORC_PASS_SHAPE)

/** How far it is clear around a pixel, as 1 / the distance. */
void main() {
  Walk walk = walkOf(gl_FragCoord.xy / u[0].xy);
  float pixel = texel() / LENS;
  float t = walk.start;
  float clear_ = t;
  float rate = 1.0 / hurry(walk);
  vec4 page = pageOf(1.0, walk.side);
  for (int i = 0; i < 160; i++) {
    vec3 p = bodyAt(walk, t);
    float gap = p.y - roof(p, page).x - 2.0 * pixel * t;
    if (gap < 0.0 || t > walk.end) break;
    clear_ = t;
    t += max(min(0.8 * gap * rate, 0.06 * t), 0.006 + 2.0 * pixel * t + stepOut(t));
  }
  outColor = vec4(1.0 / clear_, 0.0, 0.0, 1.0);
}

#else

const int STEPS = 56;

/** The cloud's light at a place of the map, with the haze before it. */
vec3 shine(vec4 kept, Walk walk, float t, vec2 glow, float wide, vec3 dull) {
  vec2 at = walk.look.xz * t;
  float deep = kept.y;
  vec3 way = exp(-deep * vec3(1.0, 0.25, 0.06)) * vec3(1.6, 0.5, 0.16) * vec3(1.0, kept.z, kept.z);
  // The sun comes in by one opening, and a little by another over the head.
  vec2 off = fromSpot(at, 3.2);
  vec2 high = fromSpot(at, 0.9) + vec2(0.6, 0.0);
  way *= vec3(0.06, 0.06, 0.02) + exp(-dot(off * off, vec2(0.5, 0.3))) + vec3(0.3, 0.25, 0.06) * exp(-1.5 * dot(high, high));
  // Far away an edge is thinner than a pixel, and burns less.
  way.x *= exp(-150.0 * wide);
  float all = way.x * glow.x + way.y * glow.y + way.z;
  vec3 color = paletteEnd() * all * 0.8 + paletteStart() * kept.w;
  return mix(dull, color, exp(-(0.01 + 0.2 * u[4].w * u[4].w) * t * (1.2 + 0.12 * t)) * ramp(t, GONE, 0.6 * GONE));
}

void main() {
  vec2 uv = gl_FragCoord.xy / u[0].xy;
  vec3 sun = sunWay();
  vec3 ahead = lookOf(uv);
  Walk walk = walkOf(uv);
  vec3 look = walk.look;
  if (look.y > -0.003) {
    outColor = vec4(sqrt(max(air(ahead, sun) * mix(0.25, 1.0, exp(min(ahead.y, 0.0) * 26.0)), vec3(0.0))), 1.0);
    return;
  }
  sun.y = -sun.y;
  float facing = dot(look, sun);
  // How much of the sun's light the cloud throws to the eye: at its rim, and from a little deeper.
  vec2 glow = vec2(0.5 * scatter(facing, 0.8) + 0.6 * scatter(facing, -0.15), 0.5 * scatter(facing, 0.45) + 0.5);
  float pixel = texel() / LENS;
  // The nearest that the rough pass found around this pixel.
  vec2 e = 4.0 / u[0].xy;
  float near = max(textureLod(t1, uv, 0.0).x, max(max(textureLod(t1, uv + e, 0.0).x, textureLod(t1, uv - e, 0.0).x),
    max(textureLod(t1, uv + vec2(e.x, -e.y), 0.0).x, textureLod(t1, uv + vec2(-e.x, e.y), 0.0).x)));
  float t = max(walk.start, 0.99 / near);
  vec3 low = air(normalize(vec3(look.x, 0.004, look.z)), sun);
  vec3 dull = mix(palette(0.7), -log(1.0 - min(low, vec3(0.97))) / 1.35, ramp(look.y, -0.24, 0.0));
  float rate = 1.0 / hurry(walk);
  // One loop with one read in each turn, whether a look still walks or is on its way back to the face it has
  // crossed: neighbours on a chip wait for each other.
  float before = t;
  float was = 1.0;
  float gap = 1.0;
  int tries = 0;
  vec4 kept = vec4(0.0);
  for (int i = 0; i < STEPS && t <= walk.end; i++) {
    float wide = pixel * t;
    float here = tries == 0 ? t : mix(before, t, tries > 2 ? 0.5 : clamp(was / (was - gap), 0.05, 0.95));
    vec3 p = bodyAt(walk, here);
    vec4 there = roof(p, pageOf(floor(ramp(wide, 0.0012, 0.0045) * 2.0 + 0.5), walk.side));
    float far = p.y - there.x;
    if (far < 0.0) {
      kept = there;
      t = here;
      gap = far;
      tries = max(tries, 1);
    } else {
      before = here;
      was = far;
      if (tries == 0) t += max(min(0.8 * far * rate, 0.04 * t), 0.0016 + 1.5 * wide * (1.0 + 0.1 * float(i)) + stepOut(t));
    }
    if (tries > 0) {
      tries++;
      if (tries > 7 || t - before <= 0.4 * wide) break;
    }
  }
  // Beyond the end of the walk there is only haze.
  vec3 light = 1.0 - exp(-1.35 * (t <= walk.end ? shine(kept, walk, t, glow, pixel * t, dull) : dull));
  outColor = vec4(sqrt(max(light, vec3(0.0))), 1.0);
}

#endif
#endif
#endif
#else

uniform sampler2D t0;

/** A step in brightness from which on an edge is smoothed in full. */
const float EDGE = 0.10;

/** The last step: along an edge its stairs are smoothed, all else stays as it was drawn. */
void main() {
  vec2 uv = gl_FragCoord.xy / u[0].xy;
  vec2 e = 1.0 / u[0].xy;
  vec3 color = textureLod(t0, uv, 0.0).rgb;
  vec3 a = textureLod(t0, uv + e * vec2(-0.5, -0.5), 0.0).rgb;
  vec3 b = textureLod(t0, uv + e * vec2(0.5, -0.5), 0.0).rgb;
  vec3 c = textureLod(t0, uv + e * vec2(-0.5, 0.5), 0.0).rgb;
  vec3 d = textureLod(t0, uv + e * vec2(0.5, 0.5), 0.0).rgb;
  // Green is close enough to how bright it looks.
  vec2 rise = vec2(b.g + d.g - a.g - c.g, c.g + d.g - a.g - b.g);
  float steep = max(abs(rise.x), abs(rise.y));
  if (steep > 0.3 * EDGE) {
    vec2 way = e * vec2(-rise.y, rise.x) / steep;
    vec3 along = 0.25 * (textureLod(t0, uv + 0.6 * way, 0.0).rgb + textureLod(t0, uv - 0.6 * way, 0.0).rgb
      + textureLod(t0, uv + 1.7 * way, 0.0).rgb + textureLod(t0, uv - 1.7 * way, 0.0).rgb);
    color = mix(color, along, ramp(steep, 0.3 * EDGE, EDGE));
  }
  present(color * color);
}

#endif
