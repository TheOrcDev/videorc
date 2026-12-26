// Night Lights: city lamps out of focus at night, each one a disc by formula.
//
// - `u[2].z`: the scene, 0 a road, 1 the other shore of a bay.
// - `u[2].w`: the lens, 0 round, 1 squeezed, with a streak from side to side.
// - `u[3] = (lights, size, depth, side)`.

/** A point of light through an open lens: an even disc with a brighter rim. */
float bokeh(float q, float blur) {
  float ring = (q - 1.0 + blur + 0.04) / (0.05 + 0.5 * blur);
  return ramp(q, 1.0 + blur, 1.0 - blur) * (0.62 + 0.3 * ramp(q, 0.1, 1.0) + 0.4 * exp(-ring * ring));
}

void main() {
  float turn = loopTurn();
  float print = texel();
  vec2 view = frame();
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view;
  bool bay = u[2].z > 0.5;
  bool squeezed = u[2].w > 0.5;
  float n = u[3].x;
  uint seed = seedOf(1u);
  uint dustSeed = seedOf(5u);
  float pick = random1(seedOf(2u));
  // Where they weigh: to the sides, or up and down in a tall picture.
  vec2 shift = (u[3].w - 0.5) * vec2(1.4, 0.5) * max(view - 1.0, 0.0);
  vec3 light = paletteStart()
    * (0.55 + (bay ? 1.6 * exp(-6.0 * abs(p.y - shift.y + 0.08)) : 0.9 * ramp(p.y, 0.5, -0.6)));
  vec3 streak = palette(0.25);

  // Below the shore, the water: it pulls each light down and breaks it.
  float water = -0.09 + shift.y - p.y;
  vec2 wave = vec2(0.0);
  if (bay && water > 0.0) {
    wave = noise2(vec2(p.x * 3.0, log(water + 0.03) * 9.0), seedOf(4u), vec2(cos(turn), sin(turn)));
  }

  // The shore's lights stand in order from side to side, and none reaches
  // farther than `span`: only those around the pixel count.
  int start = 0;
  int stop = int(n);
  if (bay) {
    float span = 8.0 * u[3].y;
    float pitch = 1.15 * view.x / n;
    float middle = (p.x + 0.575 * view.x) / pitch;
    start = max(int(floor(middle - span / pitch)) - 1, 0);
    stop = min(int(ceil(middle + span / pitch)) + 1, stop);
  }
  for (int i = start; i < stop; i++) {
    uint bits = hashCell(vec2(float(i), 0.0), seed);
    vec3 dice = random3(bits);
    vec3 more = random3(hash(uvec2(bits, 1u)));
    vec2 at;
    // 1 for a close one; its place in the palette; its light.
    float close;
    float tone;
    float power;
    if (bay) {
      float x = (float(i) + 0.5 + 0.8 * (dice.x - 0.5)) / n - 0.5;
      float from = x - shift.x / view.x;
      float hill = exp(-30.0 * from * from) * (i % 3 == 0 ? 0.0 : dice.z);
      close = 0.2 + 0.35 * dice.y * dice.y * dice.y * (1.0 - hill);
      at = vec2(x * 1.15 * view.x - shift.x, -0.08 + 0.03 * more.z + 0.2 * hill);
      tone = 0.25 + 0.75 * more.x;
      power = mix(1.0, 0.45, hill);
    } else {
      float part = float(i) / n;
      float hand = (i & 1) == 0 ? 1.0 : -1.0;
      if (part < 0.42) {
        // Lamps in even steps along the road.
        close = 1.15 / (1.0 + 0.5 * float(i / 2) + (hand < 0.0 ? 1.3 : 0.0));
        at = vec2(hand > 0.0 ? 0.8 : -0.66, 0.5);
        tone = dice.x < 0.75 ? 0.7 : 0.9;
        power = 0.8;
      } else if (part < 0.74) {
        // Cars that come and go, two lights each.
        vec3 car = random3(hashCell(vec2(float(i / 2), 2.0), seed));
        bool comes = car.z < 0.5;
        close = mix(0.14, 0.95, fract(0.618 * float(i / 2) + car.x * 0.3 + pick));
        at = vec2((comes ? -0.3 : 0.4) + 0.1 * hand, -0.4);
        tone = comes ? 1.0 : 0.25;
        power = comes ? 0.8 : 0.9;
      } else {
        // Windows far behind.
        close = 0.13 + 0.12 * dice.z;
        at = vec2((dice.x - 0.4) * 4.0, 0.1 + 2.2 * dice.y * dice.y);
        tone = more.x < 0.25 ? 0.45 : 0.7 + 0.3 * more.y;
        power = 0.4;
      }
      at = vec2(0.3 * (1.0 - close) * (1.0 - close), 0.02) + at * close;
    }
    at += shift + close * 0.035 * vec2(sin(turn + 6.28 * more.x), cos(turn + 6.28 * more.y));
    float radius = u[3].y * mix(1.0, 1.6 * close, u[3].z);
    vec2 d = p - at;
    if (!bay && !squeezed && dot(d, d) > 64.0 * radius * radius) {
      // Too far for its glow, and beside the stain it leaves on the road.
      if (abs(d.x) > 3.2 * radius || p.y > shift.y + 0.02 - 0.34 * close) continue;
    }
    power *= mix(0.45, 1.15, more.y) * (1.0 + 0.5 * sin(turn + 6.28 * more.z))
      * mix(1.1, 0.3, clamp(close, 0.0, 1.0));
    vec3 own = palette(tone) * power;
    if (squeezed) {
      float thin = 0.0012 + 0.003 * close;
      float wide = max(thin, 0.6 * print);
      float reach = abs(d.x) / (0.25 + 0.6 * close);
      light += mix(own, streak * power, 0.6) * exp(-d.y * d.y / (wide * wide)) * thin / wide * exp(-3.0 * reach) * 1.5;
      light += streak * power * 0.1 * exp(-abs(d.y) * 30.0 - 3.0 * reach);
      d.x *= 1.9;
    }
    if (bay) {
      if (water > 0.0) {
        float w = (d.x + wave.x * 0.25 * water) / (0.6 * radius + 0.06 * water);
        light += own * 0.5 * exp(-w * w - 6.0 * water) * (1.0 + 1.3 * wave.y);
      }
    } else {
      // The road is damp: a long pale stain under each one.
      float under = shift.y + 0.02 - 0.5 * close - p.y;
      float w = (p.x - at.x) / (0.9 * radius);
      light += own * 0.16 * exp(-w * w - 5.0 * max(under, 0.0)) * ramp(under, -0.1 * close, 0.16 * close);
    }
    float q = length(d) / radius;
    light += own * (0.05 * exp(-1.1 * q * q) + 0.012 * exp(-0.12 * q * q));
    if (q > 1.2) continue;
    // The barrel of the lens cuts it near the corners, and the same dust shows in all of them.
    q = max(q, length(d / radius + 0.8 * at / length(view)) / 1.12);
    float dust = noise2(d / radius * 4.0 + 32.0, dustSeed, vec2(1.0, 0.0)).x;
    float blur = 0.025 + print / radius;
    // Each colour focuses at its own distance: red outside, blue inside.
    light += own * (1.0 - 0.14 * ramp(dust, -0.1, 0.5))
      * vec3(bokeh(q / 1.012, blur), bokeh(q, blur), bokeh(q / 0.985, blur));
  }
  // Many lights in one place get brighter more and more slowly, as on film.
  float most = max(max(light.r, light.g), max(light.b, 1e-4));
  light *= 1.15 * (1.0 - exp(-most)) / most;
  present(fineGrain(light, p, 0.12, seedOf(9u)));
}
