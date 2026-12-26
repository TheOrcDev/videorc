// Horizon: a thin line of light on the edge of a dark planet.
//
// - `u[3] = (curve, height, light, glow)`.
// - `u[4] = (edge width in short sides, haze, 1 with the sky above the edge or
//   -1 below it, 0)`.
// - Palette: the first colour is the ground, the last one the edge itself.

/** The palette without the corner each stop makes: in a wide gradient they show as lines. */
vec3 tint(float air) {
  float at = 1.0 - exp(-air);
  return 0.25 * (palette(at - 0.09) + palette(at + 0.09)) + 0.5 * palette(at);
}

/** How bright the stars are, 0 to 1 and more. Finer than a pixel, a star spreads over it. */
float stars(vec2 p, float amount, uint seed, float turn, float print) {
  vec3 light = vec3(0.0);
  for (int i = 0; i < 3; i++) {
    float size = 5.0 * exp2(1.35 * float(i));
    float cellPrint = print * size;
    vec2 at = p * size;
    vec2 corner = floor(at - 0.5);
    for (int j = 0; j < 4; j++) {
      vec2 cell = corner + vec2(float(j & 1), float(j >> 1));
      uint bits = hashCell(cell, seed + uint(i) * 131u);
      vec3 dice = random3(bits);
      float seen = ramp(amount * 1.05, dice.x, dice.x + 0.02);
      // Most cells hold no star.
      if (seen <= 0.0) continue;
      uint more = hash(uvec2(bits, 5u));
      vec3 other = random3(more);
      vec2 off = at - cell - random2(hash(uvec2(more, 3u)));
      float rare = dice.y * dice.y;
      rare *= rare;
      float bright = 0.02 + rare * rare;
      float wide = (0.0045 + 0.0105 * sqrt(bright)) * exp2(0.7 * float(i));
      float drawn = max(wide, 0.75 * cellPrint);
      float spot = exp(-dot(off, off) / (drawn * drawn)) * wide * wide / (drawn * drawn);
      float twinkle = 1.0 + 0.35 * sin(turn * (1.0 + floor(3.0 * other.y)) + TAU * other.x);
      vec3 heat = mix(
        mix(vec3(1.0, 0.62, 0.36), vec3(1.0, 0.95, 0.9), min(2.0 * other.z, 1.0)),
        vec3(0.62, 0.76, 1.0),
        max(2.0 * other.z - 1.0, 0.0));
      light += heat * spot * bright * twinkle * seen;
    }
  }
  return 10.0 * dot(light, vec3(0.2126, 0.7152, 0.0722));
}

void main() {
  float turn = loopTurn();
  vec2 spin = vec2(cos(turn), sin(turn));
  float print = texel();
  vec2 view = frame();
  float curve = u[3].x;
  float glow = u[3].w;
  float haze = u[4].y;
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view * u[4].z;

  // From the top of the edge, written so that it also holds with no curve.
  float bend = 2.2 * curve * curve / min(view.x, 1.4);
  vec2 q = p - vec2(0.0, (u[3].y - 0.5) * view.y);
  float lift = 2.0 * q.y + bend * dot(q, q);
  float away = lift / (1.0 + sqrt(max(1.0 + bend * lift, 0.0)));
  float along = bend > 0.001 ? atan(bend * q.x, 1.0 + bend * q.y) / bend : q.x;
  float off = along - ((u[3].z - 0.5) * view.x + 0.05 * sin(turn));

  // Air thins out quickly with height. Its light reaches along the edge and glares around the sun.
  float past = max(away, 0.0);
  float deep = max(-away, 0.0);
  float tall = 0.012 + 0.1 * glow;
  float close = 1.0 / (1.0 + mix(4.0, 16.0, curve) * off * off);
  float reach = pow(close, 0.8);
  float glare = 1.0 / (1.0 + 40.0 * off * off + 160.0 * away * away / (0.25 + glow));

  vec3 light;
  float solid = edge(away, print);
  if (solid > 0.0) {
    // Dust lies in thin layers.
    float layer = noise2(vec2(off * 2.5, 5.0 * log(1.0 + 6.0 * past / tall)), seedOf(1u), spin).x;
    float band = past / tall - 2.4 - layer;
    float veil = exp(-past / tall * (1.0 + 1.4 * haze * layer)) + 0.3 * haze * exp(-band * band * 9.0);
    float air = 1.1 * reach * veil + 1.3 * glow * glare * sqrt(glare)
      + 0.16 * glow / (1.0 + 7.0 * (off * off + away * away));
    light = tint(1.6 * air);
    // The light of the air drowns the stars near the edge.
    float dark = exp(-9.0 * air);
    if (dark > 0.002) {
      light = mix(light, paletteEnd(), clamp(0.6 * dark * stars(p, 0.2, seedOf(2u), turn, print), 0.0, 1.0));
    }
  }
  if (solid < 1.0) {
    // The ground is dark, but the clouds next to the edge catch some of that light.
    vec2 at = vec2(off * 5.0, 34.0 * sqrt(deep + 0.0004));
    uint seed = seedOf(3u);
    float cloud = 0.0;
    float total = 0.0;
    float weight = 1.0;
    float scale = 1.0;
    for (int i = 0; i < 5; i++) {
      float seen = detailFade(30.0 * print * scale);
      total += weight;
      if (seen > 0.0) cloud += noise2(at * scale, seed + uint(i) * 7919u, spin).x * weight * seen;
      weight *= 0.55;
      scale *= 2.0;
    }
    float lit = reach * (0.5 + 0.9 * cloud / total) * exp(-deep / (0.02 + 0.05 * glow))
      + 0.55 * glow * glare * glare;
    lit = max(lit, 0.0);
    vec3 ground = mix(paletteStart() * 0.4, tint(1.1 * lit), 1.0 - exp(-8.0 * lit));
    light = solid > 0.0 ? mix(ground, light, solid) : ground;
  }

  float drawn = stripe(away, u[4].x * (0.15 + 1.4 * close), print);
  present(mix(light, paletteEnd(), drawn * ramp(close, -0.05, 0.75)));
}
