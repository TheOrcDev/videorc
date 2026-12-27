// Smoke: a few thin sheets of smoke that rise, open and curl, or lie on the
// ground.
//
// - `u[2].z`: 0 a thread that rises, 1 fog on the ground.
// - `u[3] = (amount, sheets, curl, rise)`, `u[4].x`: softness.

/** A noise's slope, and how the slope itself changes: along x, along y, across. */
struct Bend {
  vec2 slope;
  vec3 change;
};

Bend noiseBend(vec2 p, uint seed, vec2 spin) {
  vec2 cell = floor(p);
  vec2 f = p - cell;
  vec2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  // How fast `w` changes, and how fast that changes.
  vec2 ease = f * (1.0 - f);
  vec2 bow = 60.0 * ease * (1.0 - 2.0 * f);
  ease = 30.0 * ease * ease;
  Corners corners = cornersOf(cell, seed, spin);
  float a = dot(corners.a, f);
  float b = dot(corners.b, f - vec2(1.0, 0.0));
  float c = dot(corners.c, f - vec2(0.0, 1.0));
  float d = dot(corners.d, f - vec2(1.0, 1.0));
  // From the left corners to the right ones, and from the lower to the upper ones.
  vec2 climb = vec2(mix(b - a, d - c, w.y), mix(c - a, d - b, w.x));
  vec2 toRight = mix(corners.b - corners.a, corners.d - corners.c, w.y);
  vec2 toTop = mix(corners.c - corners.a, corners.d - corners.b, w.x);
  Bend bend;
  bend.slope = mix(mix(corners.a, corners.b, w.x), mix(corners.c, corners.d, w.x), w.y) + ease * climb;
  bend.change = vec3(
    2.0 * ease * vec2(toRight.x, toTop.y) + bow * climb,
    ease.x * toRight.y + ease.y * toTop.x + ease.x * ease.y * ((d - c) - (b - a)));
  return bend;
}

/** Where the whirls take the point `from`, and a step to the right and up from it. */
struct Stirred {
  vec2 from;
  vec2 to;
  vec2 right;
  vec2 above;
};

/** Moves `p` as whirls stir a liquid. Two whirls of each size, then half as large. */
Stirred stir(vec2 p, float amount, int steps, uint seed, vec2 spin) {
  Stirred whirls;
  whirls.from = p;
  whirls.right = vec2(1.0, 0.0);
  whirls.above = vec2(0.0, 1.0);
  for (int i = 0; i < steps; i++) {
    float size = float(1 << (i / 2));
    Bend bend = noiseBend(p * size, seed + uint(i) * 7919u, spin);
    p += vec2(bend.slope.y, -bend.slope.x) * amount / size;
    whirls.right += amount * vec2(dot(bend.change.zy, whirls.right), -dot(bend.change.xz, whirls.right));
    whirls.above += amount * vec2(dot(bend.change.zy, whirls.above), -dot(bend.change.xz, whirls.above));
  }
  whirls.to = p;
  return whirls;
}

float heightOf(vec2 q) {
  return max(u[2].z < 0.5 ? q.x : q.y, 0.0) / u[3].w;
}

float widthOf(float up, vec3 b) {
  return u[2].z < 0.5
    ? 0.007 + 0.08 * up + 0.42 * up * up * (0.6 + 0.8 * b.x)
    : 0.3 * u[3].w * (0.6 + 0.6 * b.x);
}

/** Where a point enters the whirls. A thread wavers on its way up. */
vec2 beforeWhirls(vec2 q, int i, vec3 way, float turn) {
  if (u[2].z < 0.5) {
    q.y += u[3].z * (0.015 + 0.2 * heightOf(q))
      * (sin(4.1 * q.x + 6.28 * way.x - turn) + 0.5 * sin(7.3 * q.x + 6.28 * way.y - 2.0 * turn));
    return q * 1.2;
  }
  return q * vec2(0.7, 1.3) + 3.0 * float(i);
}

/** Where a point falls along sheet `i` and across it. `whirls` were read at it or right beside it. */
vec2 place(vec2 q, int i, vec3 a, vec3 b, vec3 way, float turn, Stirred whirls) {
  float up = heightOf(q);
  float wide = widthOf(up, b);
  vec2 before = beforeWhirls(q, i, way, turn);
  vec2 off = before - whirls.from;
  vec2 after = whirls.to + off.x * whirls.right + off.y * whirls.above;
  if (u[2].z < 0.5) {
    // One thread that goes up, wavers and then opens.
    q = mix(before, after, ramp(up, 0.1, 0.8)) / 1.2;
    q.y += (a.y - 0.5) * 0.8 * up * up;
  } else {
    // Sheets that lie one over another, as far as the picture goes.
    q = (after - 3.0 * float(i)) / vec2(0.7, 1.3);
    q.y -= u[3].w * (0.06 + 0.13 * float(i)) + 0.08 * sin(1.3 * q.x + 6.28 * a.y + turn);
  }
  return vec2(q.x, q.y / wide);
}

/** Sheet `i`: how much of it falls on the pixel, and from which part. */
vec2 sheet(vec2 q, int i, float turn, vec2 spin) {
  bool rising = u[2].z < 0.5;
  uint bits = hashCell(vec2(float(i), 0.0), seedOf(1u));
  vec3 a = random3(bits);
  vec3 b = random3(hash(uvec2(bits, 3u)));
  vec3 way = random3(seedOf(2u));
  uint whirl = seedOf(3u);
  Stirred whirls = stir(beforeWhirls(q, i, way, turn), (rising ? 0.36 : 0.7) * u[3].z, rising ? 3 : 4, whirl, spin);
  vec2 at = place(q, i, a, b, way, turn, whirls);
  float up = heightOf(q);
  float wide = widthOf(up, b);
  float there = rising
    ? ramp(at.x, -0.03, 0.05) * ramp(up, 1.3, 0.3)
    : exp(-2.2 * up * up) * (0.6 + 0.5 * a.z);
  float open = rising ? ramp(up, 0.0, 0.6) : 1.0;
  if (there <= 0.0) return vec2(0.0);
  vec4 along = (rising ? vec4(2.6, -3.9, 5.6, 8.3) : vec4(1.1, -1.7, 2.9, 4.7))
    * (0.8 + 0.4 * vec4(b, a.z));
  vec4 across = vec4(2.2, 4.1, 6.3, 9.9) * (0.85 + 0.3 * vec4(a, b.x));
  vec4 tall = vec4(0.95, 0.5, 0.28, 0.12) * 1.2 * u[3].z * open;
  // Past its folds the sheet can't fall on the pixel.
  if (abs(at.y) > 1.2 + dot(tall, vec4(1.0)) + 0.4 / wide) return vec2(0.0);
  vec4 phase = TAU * vec4(a.yz, b.xy) + turn * vec4(-1.0, 1.0, -2.0, -2.0);
  // The whirls stretch it, here more and there less. Asked of each point:
  // `dFdx` holds for four pixels, and a narrow fold came out as dashes.
  float print = texel();
  vec2 aside = place(q + vec2(print, 0.0), i, a, b, way, turn, whirls) - at;
  vec2 above = place(q + vec2(0.0, print), i, a, b, way, turn, whirls) - at;
  vec2 scale = sqrt(aside * aside + above * above) / print;
  // Where they fold the air over itself a sheet would have no width at all.
  scale = vec2(clamp(scale.x, 0.5, 2.0), max(scale.y, (rising ? 0.6 : 1.2) / wide));
  float softness = u[4].x;
  float blur = (0.003 + 0.07 * softness * softness) * (1.0 + 2.0 * up) * min(scale.y, 1.5 / wide);
  // Rising smoke is one sheet or a few and shows its threads; fog is many, and soft.
  int nodes = rising ? 28 : 14;
  vec2 seen = foldedSheet(at, scale, tall, along, across, phase, blur, print, vec4(TAU * b + turn, 0.3), nodes);
  return vec2(seen.x * there, seen.y);
}

void main() {
  float turn = loopTurn();
  vec2 spin = vec2(cos(turn), sin(turn));
  vec2 view = frame();
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view;
  // `q.x` goes along the smoke's way, from 0 where it is born.
  vec2 q = u[2].z < 0.5
    ? vec2(p.y + 0.5 * view.y, 0.2 * view.x - p.x)
    : vec2(p.x, p.y + 0.5 * view.y);
  float amount = u[3].x;
  vec3 light = paletteStart();
  for (int i = int(u[3].y) - 1; i >= 0; i--) {
    vec2 seen = sheet(q, i, turn, spin);
    float cover = 1.0 - exp(-1.3 * amount * amount * seen.x);
    if (cover <= 0.0) continue;
    light = mix(light, palette(clamp(0.38 + 0.6 * cover + 0.12 * seen.y, 0.1, 1.0)), cover);
  }
  present(fineGrain(light, p, 0.08, seedOf(9u)));
}
