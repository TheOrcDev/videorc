// Veils: thin glowing sheets that lie over each other, folded and seen on edge.
//
// - `u[2].z`: 0 they stream across the picture, 1 they rise like a flame,
//   2 they turn around a dark middle.
// - `u[3] = (core x, y from the lower left corner 0 to 1, size in short sides,
//   veils)`: the core is the brightest place.
// - `u[4] = (how much they fold, how sharp they are, 0, 0)`.
// - Palette: the first colour is the ground, the last one the brightest edge.

/** Veil `i`: how much of it falls on the pixel, and from which part. */
vec2 veil(vec2 p, int i, float print) {
  float turn = loopTurn();
  uint bits = hashCell(vec2(float(i), 0.0), seedOf(1u));
  vec3 a = random3(bits);
  vec3 b = random3(hash(uvec2(bits, 3u)));
  bool even = i % 2 == 0;
  vec2 at;
  vec2 scale;
  float there;
  vec4 along;
  // Whole numbers of turns: the loop closes.
  vec4 drift;
  if (u[2].z < 0.5) {
    // Narrow at the core and wider to both sides, each at its own angle.
    float angle = (a.x - 0.5) * 0.9 + (even ? 0.3 : -0.45);
    p = vec2(cos(angle) * p.x + sin(angle) * p.y, cos(angle) * p.y - sin(angle) * p.x);
    p.y += 0.14 * sin(p.x * 2.3 + TAU * a.y + turn);
    float wide = mix(0.12, 0.75, ramp(abs(p.x), 0.0, 1.3));
    at = vec2(p.x, p.y / wide);
    scale = vec2(1.0, 1.0 / wide);
    there = exp(-1.2 * dot(p, p));
    along = vec4(1.4, -2.1, 3.0, -4.3) * (0.8 + 0.4 * vec4(b, a.z));
    drift = vec4(1.0, -1.0, 1.0, -1.0);
  } else if (u[2].z < 1.5) {
    // Narrow at the bottom, wider and more bent on the way up.
    p.x += (a.x - 0.5) * 0.25 + (0.05 + 0.16 * p.y) * sin(p.y * 3.1 + TAU * a.y - turn);
    float wide = mix(0.07, 0.7, ramp(p.y, -0.25, 1.5));
    at = vec2(p.y, p.x / wide);
    scale = vec2(1.0, 1.0 / wide);
    there = ramp(p.y, -0.3, 0.12) * exp(-1.1 * p.y * p.y);
    along = vec4(2.1, 3.1, 4.5, 6.4) * (0.8 + 0.4 * vec4(b, a.z));
    drift = vec4(-1.0, -2.0, -2.0, -3.0);
  } else {
    // Along the angle, so whole numbers here too: there is no seam at the left.
    float away = max(length(p), 0.02);
    at = vec2(atan(p.y, p.x), 2.1 * log(2.0 * away) - 0.25);
    scale = vec2(1.0, 2.1) / away;
    there = 1.0;
    along = vec4(1.0, -2.0, 3.0 + floor(3.0 * a.x), -5.0 - floor(3.0 * b.x)) * (even ? 1.0 : -1.0);
    drift = vec4(1.0, -1.0, 1.0, -1.0);
  }
  vec4 across = vec4(2.1, 3.9, 6.1, 9.7) * (0.85 + 0.3 * vec4(a, b.x));
  vec4 tall = vec4(0.95, 0.57, 0.3, 0.11) * u[4].x;
  vec4 phase = TAU * vec4(a.yz, b.xy) + turn * drift;
  float dull = 1.0 - u[4].y;
  float blur = (0.0012 + 0.04 * dull * dull) * scale.y + 0.009 * float(i * i);
  vec2 seen = foldedSheet(at, scale, tall, along, across, phase, blur, print, vec4(TAU * b + turn, 0.32), 28);
  return vec2(seen.x * there, seen.y);
}

void main() {
  float size = u[3].z;
  vec2 p = (gl_FragCoord.xy / u[0].xy - u[3].xy) * frame() / size;
  float heat = exp(-2.5 * dot(p, p));
  vec3 light = mix(paletteStart(), palette(0.25), 0.09 * heat);
  for (int i = int(u[3].w) - 1; i >= 0; i--) {
    vec2 seen = veil(p, i, texel() / size);
    float cover = 1.0 - exp(-0.38 * exp2(-0.4 * float(i)) * (0.75 + 1.1 * heat * heat) * seen.x);
    if (cover <= 0.0) continue;
    float tone = 0.24 + 0.2 * seen.y + 0.22 * heat + 0.75 * cover * cover;
    light = mix(light, palette(clamp(tone, 0.0, 1.0)) * (1.0 + 0.5 * cover), cover);
  }
  present(light);
}
