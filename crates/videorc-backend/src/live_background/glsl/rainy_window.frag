// Rainy Window: drops on cold glass, a warm lamp far behind.
//
// - `u[3]`, `u[4]`: the evening outside, below and above.
// - `u[5]`, `u[6]`: the warm light and the cool one.
// - `u[7]`: the mist on the glass, and how much of it.
// - `u[8]`, `u[9]`: the glint on a drop, and the warm shine at its foot.
// All colours in linear light.

/** What is behind the glass, out of focus. */
vec3 outside(vec2 p) {
  vec2 view = frame();
  vec2 warm = p - vec2(0.3375, -0.16) * view;
  vec2 cool = p - vec2(-0.405, 0.2) * view;
  return mix(u[3].rgb, u[4].rgb, ramp(p.y / view.y, -0.6, 0.4))
    + u[5].rgb * exp(-6.0 * dot(warm, warm))
    + u[6].rgb * exp(-5.0 * dot(cool, cool));
}

/** Lays a round drop on the glass if it is thicker here than what is there. */
void addDrop(vec2 from, float radius, inout vec2 bulge, inout float cover) {
  float away = length(from) / radius;
  if (away < 1.0) {
    float own = ramp(away, 1.0, 1.0 - 2.2 * texel() / radius);
    if (own > cover) {
      cover = own;
      bulge = from / radius;
    }
  }
}

void main() {
  vec2 view = frame();
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view;
  float loop = u[0].z / u[2].x;
  vec2 bulge = vec2(0.0);
  float cover = 0.0;

  // Drops that sit: four sizes, each in its own turned grid. They grow,
  // stay and dry up once a loop.
  for (int i = 0; i < 4; i++) {
    float grid = i == 0 ? 0.021 : i == 1 ? 0.047 : i == 2 ? 0.088 : 0.16;
    float turn = 0.3 * float(i);
    vec2 q = vec2(cos(turn) * p.x + sin(turn) * p.y, cos(turn) * p.y - sin(turn) * p.x) / grid
      + float(i) * vec2(3.3, 7.1);
    ivec2 cell = ivec2(floor(q));
    // One throw says if there is a drop; mixed on, it gives the rest.
    uint first = diceBits(cell, i + 1);
    if (random1(first) > (i == 3 ? 0.3 : 0.35)) continue;
    uint second = mixBits(first + 0x9e3779b9u);
    vec2 kind = random2(second);
    vec2 lean = random2(mixBits(second + 0x9e3779b9u)) - 0.5;
    float age = fract(loop + kind.x);
    float radius = ((i == 0 ? 0.12 : 0.13) + 0.17 * kind.y)
      * (0.45 + 0.55 * ramp(age, 0.04, 0.18) * ramp(age, 0.92, 0.78));
    vec2 from = q - floor(q) - 0.5 - lean * (1.0 - 2.4 * radius);
    // None is quite round.
    from += 0.32 * (float(first & 255u) / 255.0 - 0.5) * vec2(from.y, -0.4 * from.x);
    addDrop(from * grid, radius * grid, bulge, cover);
  }

  // Drops that run, two sets of columns half a column apart. Behind each one
  // the glass is clear, with small drops left on it, and mists over again.
  float wiped = 0.0;
  const float COLUMN = 0.15;
  for (int i = 0; i < 2; i++) {
    float shift = 0.5 * float(i);
    float place = floor(p.x / COLUMN + shift);
    int column = int(place);
    float kind = dice(column, 70 + i);
    if (kind > 0.7) continue;
    vec3 own = random3(diceBits(ivec2(column, 17), 80 + i));
    float age = fract(loop + own.x);
    // It has left the picture when four fifths of the loop are over; what it
    // wiped is gone when it starts again.
    float fall = 0.5 * view.y + 0.08 - 1.25 * (view.y + 0.14) * (age + 0.022 * sin(TAU * 6.0 * age + 40.0 * kind));
    float mist = ramp(age, 1.0, 0.8);
    float radius = 0.016 + 0.01 * own.y;
    float middle = (place + 0.5 + 0.35 * (own.z - 0.5) - shift) * COLUMN;
    float sway = 0.01125 * sin(11.0 * p.y + 50.0 * kind) + 0.0045 * sin(27.0 * p.y + 20.0 * kind);
    float ownSway = 0.01125 * sin(11.0 * fall + 50.0 * kind) + 0.0045 * sin(27.0 * fall + 20.0 * kind);
    float since = (p.y - fall) / 1.36;
    if (since > 0.0 && since < 0.6) {
      float side = p.x - middle - sway;
      float path = ramp(abs(side), 0.85 * radius, 0.55 * radius) * mist;
      cover *= 1.0 - path * ramp(since, 0.5, 0.25);
      wiped = max(wiped, path * ramp(since, 0.6, 0.0));
      float strip = floor(p.y / 0.034);
      float luck = dice(ivec2(column, int(strip)), 100 + i);
      float left = 0.48 * radius * (0.35 + 0.65 * luck) * ramp(since, 0.55, 0.0) * mist;
      if (luck > 0.35 && left > 0.002) {
        addDrop(vec2(side - 0.01 * (luck - 0.6), p.y - (strip + 0.5) * 0.034), left, bulge, cover);
      }
    }
    vec2 from = vec2(p.x - middle - ownSway, p.y - fall);
    from.y *= from.y > 0.0 ? 0.55 : 1.02;
    from.x *= 1.0 + 0.9 * clamp(from.y / radius, 0.0, 1.0);
    addDrop(from, radius, bulge, cover);
  }

  vec3 light = mix(outside(0.8 * p), u[7].rgb, u[7].w);
  if (wiped > 0.0) light = mix(light, 0.72 * outside(p), 0.75 * wiped);
  if (cover > 0.0) {
    // A drop is a small lens: the evening upside down in it.
    float rim = dot(bulge, bulge);
    vec3 lens = outside(0.55 * p - bulge * (0.35 + 0.65 * rim) * vec2(0.85, 0.95)) * (1.25 - 0.75 * rim * rim);
    vec2 glint = bulge - vec2(-0.36, 0.46);
    lens += 0.65 * u[8].rgb * exp(-34.0 * dot(glint, glint));
    lens += u[9].rgb * clamp(-bulge.y, 0.0, 1.0) * rim * (1.0 - rim) * clamp(0.4 + p.x, 0.0, 1.0);
    light = mix(light, lens, cover);
  }
  present(light);
}
