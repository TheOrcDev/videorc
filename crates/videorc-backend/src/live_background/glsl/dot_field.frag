// Dot Field: a cloth of fine dots or dashes that a slow wave lifts. The cloth
// is seen a little from the front, so what rises moves up in the picture.
//
// - `u[2].z`: the wave, 0 long crests, 1 round hills, 2 rings.
// - `u[2].w`: the mark, 0 a dot, 1 a dash.
// - `u[3] = (focus x, y from the lower left corner 0 to 1, spacing in short
//   sides, mark size)`.
// - `u[4] = (wave height, wave scale, 0, 0)`.

struct Cloth {
  vec2 focus;
  vec2 spin;
  float turn;
  float k;
  uint first;
  uint second;
};

/** The slow noises under the wave, read at `at` (from the focus). */
struct Drift {
  vec2 at;
  vec3 first;
  vec3 second;
};

Drift driftAt(vec2 p, Cloth cloth) {
  Drift drift;
  vec2 q = p - cloth.focus;
  float k = cloth.k;
  drift.at = q;
  drift.second = vec3(0.0);
  if (u[2].z < 0.5) {
    drift.first = noiseSlope(q * 1.15, cloth.first, cloth.spin);
    drift.second = noiseSlope(q * 0.8 + 5.0, cloth.second, vec2(cloth.spin.x, -cloth.spin.y));
  } else if (u[2].z < 1.5) {
    drift.first = noiseSlope(q * k * 0.2, cloth.first, cloth.spin);
    drift.second = noiseSlope(q * k * 0.43 + 5.0, cloth.second, cloth.spin);
  } else {
    drift.first = noiseSlope(q * 1.3, cloth.first, cloth.spin);
  }
  return drift;
}

/**
 * The cloth at a place: its height, 0 to 1, and its slope. Flat far from the
 * focus. The noises are far wider than a mark, so nearby they follow their
 * slope from where they were read.
 */
vec3 clothAt(vec2 p, Cloth cloth, Drift drift) {
  vec2 q = p - cloth.focus;
  vec2 from = q - drift.at;
  float k = cloth.k;
  float h;
  vec2 slope;
  if (u[2].z < 0.5) {
    vec2 dir = vec2(-0.53, 0.85);
    vec2 side = vec2(-0.93, -0.36);
    float first = drift.first.x + dot(from, drift.first.yz) * 1.15;
    float second = drift.second.x + dot(from, drift.second.yz) * 0.8;
    float at = dot(q, dir) * k + 3.4 * first - cloth.turn;
    float more = dot(q, side) * k * 0.62 + 3.0 * second - cloth.turn + 1.0;
    vec2 climb = dir * k + 3.4 * drift.first.yz;
    vec2 across = side * k * 0.62 + 3.0 * drift.second.yz;
    float crest = 0.8 * exp(1.7 * (sin(at) - 1.0));
    float low = 0.24 * exp(1.2 * (sin(more) - 1.0));
    h = crest + low;
    slope = crest * 1.7 * cos(at) * climb + low * 1.2 * cos(more) * across;
  } else if (u[2].z < 1.5) {
    float big = drift.first.x + dot(from, drift.first.yz) * k * 0.2;
    float small = drift.second.x + dot(from, drift.second.yz) * k * 0.43;
    // The same as tanh of half of it.
    float bump = 1.0 - 2.0 / (exp(3.0 * (2.5 * big + 0.8 * small + 0.1)) + 1.0);
    h = 0.5 + 0.5 * bump;
    slope = 0.75 * (1.0 - bump * bump) * k * (0.5 * drift.first.yz + 0.344 * drift.second.yz);
  } else {
    float away = sqrt(dot(q, q) + 0.003);
    float first = drift.first.x + dot(from, drift.first.yz) * 1.3;
    float at = away * k + 1.5 * first - cloth.turn;
    h = exp(1.5 * (sin(at) - 1.0));
    slope = h * 1.5 * cos(at) * (q / away * k + 1.5 * drift.first.yz);
  }
  float calm = exp(-1.25 * dot(q, q));
  return vec3(h * calm, slope * calm - 2.5 * q * h * calm);
}

/** How much light a place takes: some for its height, more on the face that looks at the sun. */
float toneOf(float h, vec2 bend) {
  return clamp(h * (0.25 + 0.5 * h) + 1.5 * dot(bend, vec2(0.5, -0.75)), 0.0, 1.0);
}

/** How much of a mark of size `r` covers the place `at` from its middle. */
float markAt(vec2 at, float r, vec2 bend, float print) {
  if (u[2].w < 0.5) {
    float drawn = max(r, print);
    return ramp(length(at) - drawn, 0.9 * print, -0.9 * print) * r * r / (drawn * drawn);
  }
  float lean = 0.5 + 1.9 * bend.x / (1.0 + abs(bend.x)) + 0.9 * bend.y / (1.0 + abs(bend.y));
  vec2 way = vec2(sin(lean), cos(lean)) * r * 1.5;
  float gap = length(at - way * clamp(dot(at, way) / max(dot(way, way), 1e-9), -1.0, 1.0));
  return stripe(gap, 0.62 * r, print) * min(r / print, 1.0);
}

void main() {
  float print = texel();
  vec2 view = frame();
  Cloth cloth;
  cloth.turn = loopTurn();
  cloth.spin = vec2(cos(cloth.turn), sin(cloth.turn));
  cloth.focus = (u[3].xy - 0.5) * view;
  cloth.k = TAU / (0.8 * u[4].y);
  cloth.first = seedOf(1u);
  cloth.second = seedOf(2u);

  // As tall as it can be with the rows still in order.
  float tall = 0.15 * u[4].x * u[4].y;
  float space = u[3].z;
  vec2 grid = space * vec2(0.8660254, 1.0);
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view;
  // Only the height moves, so the mark of a place is found along its own column.
  vec2 base = p;
  vec3 here = vec3(0.0);
  // The noises are read once, where the place of a cloth of middle height would be.
  Drift drift = driftAt(p - vec2(0.0, 0.4 * tall), cloth);
  for (int i = 0; i < 2; i++) {
    here = clothAt(base, cloth, drift);
    base.y -= clamp((base.y + tall * here.x - p.y) / max(1.0 + tall * here.z, 0.25), -0.12, 0.12);
  }

  vec3 light = mix(paletteStart(), palette(0.35), 0.3 * toneOf(here.x, tall * here.yz));
  // A dot that stays inside its own column is looked for in that one only.
  bool one = u[2].w < 0.5 && 0.5 * space * u[3].w + 0.9 * print < 0.5 * grid.x;
  float column = floor(p.x / grid.x + (one ? 0.5 : 0.0));
  // Of a longer mark the three nearest places: the grid is made of triangles, and the
  // fourth is never within a mark's reach.
  float right = p.x / grid.x - column;
  float odd = 0.5 * (column - 2.0 * floor(column / 2.0));
  vec2 row = vec2(base.y / grid.y, base.y / grid.y) - vec2(odd, 0.5 - odd);
  vec2 nearRow = floor(row + 0.5);
  vec2 farRow = nearRow + step(nearRow, row) * 2.0 - 1.0;
  for (int i = 0; i < (one ? 2 : 3); i++) {
    // The third is the nearer one of the two far places.
    bool second = one ? false : i == 1 || (i == 2 && right > 2.0 * abs(row.x - nearRow.x));
    float x = column + (second ? 1.0 : 0.0);
    float shift = second ? 0.5 - odd : odd;
    float y = shift + (second ? (i == 2 ? farRow.y : nearRow.y) : (i > 0 ? farRow.x : nearRow.x));
    vec2 own = vec2(x, y) * grid;
    vec3 spot = clothAt(own, cloth, drift);
    vec2 bend = tall * spot.yz;
    float tone = toneOf(spot.x, bend);
    float r = 0.5 * space * u[3].w * (0.3 + 0.7 * ramp(tone, 0.0, 0.75));
    vec2 at = p - own - vec2(0.0, tall * spot.x);
    at.y /= clamp(1.0 + tall * spot.z, 0.55, 1.25);
    float mark = markAt(at, r, bend, print);
    if (mark > 0.0) light = mix(light, palette(0.24 + 0.76 * tone), mark);
  }
  present(light);
}
