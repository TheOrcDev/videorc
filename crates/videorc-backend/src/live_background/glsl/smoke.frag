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
  vec2 dw = 30.0 * f * f * (f * (f - 2.0) + 1.0);
  vec2 ddw = 60.0 * f * (f * (2.0 * f - 3.0) + 1.0);
  Corners corners = cornersOf(cell, seed, spin);
  vec2 a = corners.a;
  vec2 b = corners.b;
  vec2 c = corners.c;
  vec2 d = corners.d;
  float va = dot(a, f);
  float vb = dot(b, f - vec2(1.0, 0.0));
  float vc = dot(c, f - vec2(0.0, 1.0));
  float vd = dot(d, f - vec2(1.0, 1.0));
  float twist = va - vb - vc + vd;
  vec2 lean = a - b - c + d;
  vec2 rest = w.yx * twist + vec2(vb, vc) - va;
  vec2 alongX = b - a + w.y * lean;
  vec2 alongY = c - a + w.x * lean;
  Bend bend;
  bend.slope = a + w.x * (b - a) + w.y * alongY + dw * rest;
  bend.change = vec3(
    2.0 * dw * vec2(alongX.x, alongY.y) + ddw * rest,
    dw.y * alongY.x + dw.x * alongX.y + dw.x * dw.y * twist);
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

/**
 * A thin sheet folded in depth and seen on edge: in x how much of it falls on
 * the pixel, in y from which part of it, -1 to 1. The sheet is a chain of
 * parabolas, and each one gives exactly where it crosses the pixel, so a fold
 * is sharp at any size and has no noise.
 */
vec2 foldedSheet(vec2 at, vec2 scale, vec4 tall, vec4 along, vec4 across, vec4 phase, float blur, float pixel, vec3 fibers) {
  // Rising smoke is one sheet or a few and shows its threads; fog is many, and soft.
  int nodes = u[2].z < 0.5 ? 28 : 14;
  float ds = 2.0 / float(nodes - 1);
  phase += along * at.x - across;
  vec4 rise = sin(phase);
  vec4 run = cos(phase);
  vec4 stepRise = sin(across * ds);
  vec4 stepRun = cos(across * ds);
  float soft = max(1.2 * pixel, blur / scale.y);
  // The widest a pixel can be on this sheet.
  float widest = length(vec2(scale.y, dot(tall, abs(along)) * scale.x)) * soft;
  float s = -1.0;
  float q0 = 0.0;
  float q1 = 0.0;
  float sum = 0.0;
  float from = 0.0;
  for (int j = 0; j < nodes; j++) {
    float q2 = s + dot(tall, rise) - at.y;
    if (j > 1) {
      // From one middle to the next, with the node as handle: lo + 2 B t + A t^2.
      float lo = 0.5 * (q0 + q1);
      float hi = 0.5 * (q1 + q2);
      // The piece stays between its two ends and its handle: most don't touch the pixel.
      bool touches = min(min(lo, hi), q1) < widest && max(max(lo, hi), q1) > -widest;
      if (touches) {
        float A = lo - 2.0 * q1 + hi;
        float B = q1 - lo;
        if (abs(A) < 1e-4) {
          B -= 0.5 * (1e-4 - A);
          A = 1e-4;
        }
        float lean = dot(tall * along, run) * scale.x;
        float w = length(vec2(scale.y, lean)) * soft;
        // Where both ways of the parabola enter the pixel and leave it; four
        // widths make a soft pixel.
        vec4 reach = w * vec4(0.25, 0.5, 0.75, 1.0);
        vec4 above = B * B - A * (lo + reach);
        vec4 under = sqrt(max(above + 2.0 * A * reach, 0.0));
        above = sqrt(max(above, 0.0));
        vec4 t0 = clamp((above - B) / A, 0.0, 1.0);
        vec4 t1 = clamp((under - B) / A, 0.0, 1.0);
        vec4 t2 = clamp((-above - B) / A, 0.0, 1.0);
        vec4 t3 = clamp((-under - B) / A, 0.0, 1.0);
        vec2 part = vec2(dot(abs(t0 - t1), vec4(1.0)), dot(abs(t2 - t3), vec4(1.0))) * 0.2 * ds / w;
        if (part.x + part.y > 0.0) {
          vec2 much = abs(vec2(t0.w - t1.w, t2.w - t3.w)) * ds;
          vec2 where = s + (0.5 * vec2(t0.w + t1.w, t2.w + t3.w) - 1.5) * ds;
          vec2 inside = 1.0 - where * where;
          part *= inside * inside;
          // Threads that fold with it. They fade when the pixel holds more than one.
          float fine = 19.0;
          for (int k = 0; k < 3; k++) {
            part *= 1.0 + 0.3 * cos(where * fine + fibers[k]) * exp(-0.02 * much * much * fine * fine);
            fine *= 2.4622888;
          }
          sum += part.x + part.y;
          from += dot(part, where);
        }
      }
    }
    q0 = q1;
    q1 = q2;
    s += ds;
    vec4 last = rise;
    rise = rise * stepRun + run * stepRise;
    run = run * stepRun - last * stepRise;
  }
  return vec2(sum, from / max(sum, 1e-4));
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
  vec2 seen = foldedSheet(at, scale, tall, along, across, phase, blur, print, TAU * b + turn);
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
