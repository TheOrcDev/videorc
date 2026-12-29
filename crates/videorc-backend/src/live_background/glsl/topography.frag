// Topography: the contour lines of slow hills.
//
// - `u[2].z`: 0 lines on shaded ground, 1 the guides glow.
// - `u[3] = (summit x, y from the lower left corner 0 to 1, terrain size in
//   short sides, contours)`.
// - `u[4] = (a guide every, line width in short sides, relief, 0)`.

/** Height of the land in curves, and its slope for each short side. */
vec3 landAt(vec2 p, vec2 summit, vec2 spin) {
  float size = u[3].z;
  vec2 q = p / size;
  vec2 from = p - summit;
  vec3 broad = noiseSlope(q + 3.0, seedOf(1u), spin);
  // Each size is turned: all in one grid, the curves would run along it.
  vec3 fold = noiseSlope(vec2(0.8 * q.x - 0.6 * q.y, 0.6 * q.x + 0.8 * q.y) * 1.9 + 7.0, seedOf(2u), spin);
  vec3 fine = noiseSlope(vec2(0.8 * q.x + 0.6 * q.y, -0.6 * q.x + 0.8 * q.y) * 4.3 + 1.0, seedOf(3u), spin);
  fold.yz = vec2(0.8 * fold.y + 0.6 * fold.z, -0.6 * fold.y + 0.8 * fold.z);
  fine.yz = vec2(0.8 * fine.y - 0.6 * fine.z, 0.6 * fine.y + 0.8 * fine.z);
  // Valleys as if water had cut them: there the curves make a V.
  float valley = sqrt(fold.x * fold.x + 0.012);
  vec3 land = vec3(
    0.62 * broad.x + 0.62 * valley + 0.05 * fine.x,
    (0.62 * broad.yz + 1.18 * fold.yz * fold.x / valley + 0.215 * fine.yz) / size);
  // One mountain. Away from it the land gets flat, and its curves few.
  float close = exp(-dot(from, from) / 0.3);
  float wild = 0.3 + 0.7 * close;
  land = land * wild + vec3(0.05 + 0.62 * close, -(0.7 * land.x + 0.62) * close * from / 0.15);
  return land * u[3].w;
}

/**
 * Signed distance to the curve where a field is 0, from its value there and
 * how steep it is. `bend` keeps tops and saddles from turning into stains.
 */
float curveAt(float value, float steep, float bend) {
  return 2.0 * value / max(steep + sqrt(steep * steep + 2.0 * abs(value) * bend), 1e-6);
}

void main() {
  float turn = loopTurn();
  vec2 spin = vec2(cos(turn), sin(turn));
  float print = texel();
  vec2 view = frame();
  vec2 p = (gl_FragCoord.xy / u[0].xy - 0.5) * view;
  vec2 summit = (u[3].xy - 0.5) * view;
  vec2 from = p - summit;
  float size = u[3].z;
  float contours = u[3].w;
  float every = max(u[4].x, 1.0);
  float width = u[4].y;
  float relief = u[4].z;
  vec3 land = landAt(p, summit, spin);
  // How fast the slope turns: how far from a curve its distance can be trusted.
  float steep = length(land.yz);
  float bend = 12.0 * contours / (size * size);
  float high = clamp(land.x / contours, 0.0, 1.0);
  float calm = 0.35 + 0.65 * exp(-1.2 * dot(from, from));
  float own = floor(land.x + 0.5);
  float away = curveAt(land.x - own, steep, bend);
  // Where there is no room for all of them, the thin ones leave.
  float room = ramp(steep * PX, 0.5, 0.22);
  vec3 light;
  if (u[2].z < 0.5) {
    bool guide = u[4].x > 0.5 && own - every * floor(own / every) < 0.5;
    float cover = guide ? stripe(away, 1.9 * width, print) : 0.6 * stripe(away, width, print) * room;
    // Shaded as if the sun came from the upper left.
    float slope = dot(land.yz, vec2(-0.64, 0.77)) * size / contours;
    vec3 ground = palette(0.85 * high) * (1.0 - relief * clamp(-0.17 * slope, -0.3, 0.4));
    light = mix(ground, paletteEnd(), cover * calm);
  } else {
    // The guides are tubes of light; the rest of the curves are barely there.
    float low = floor(land.x / every);
    vec3 inkBelow = palette(0.3 + 0.7 * clamp(low * every / contours, 0.0, 1.0));
    vec3 inkAbove = palette(0.3 + 0.7 * clamp((low + 1.0) * every / contours, 0.0, 1.0));
    light = paletteStart() + mix(inkBelow, inkAbove, land.x / every - low) * 0.16 * calm * stripe(away, 0.8 * width, print) * room;
    float wide = width / PX * 6.0;
    for (int i = 0; i < 2; i++) {
      float guide = (low + float(i)) * every;
      float gap = curveAt(land.x - guide, steep, bend);
      float far = gap / PX;
      vec3 ink = i == 0 ? inkBelow : inkAbove;
      // The light on the wall ends before the next tube, so no crease shows between two.
      float part = 1.0 - abs(land.x - guide) / every;
      float haze = part * part * (3.0 - 2.0 * part)
        * (0.5 / (1.0 + far * far / (wide * wide)) + 0.1 / (1.0 + far * far / (wide * wide * 25.0)));
      light += ink * haze * relief * calm * calm;
      light = mix(light, mix(ink, vec3(1.0), 0.55 * relief), stripe(gap, 1.8 * width, print) * calm);
    }
  }
  present(light);
}
