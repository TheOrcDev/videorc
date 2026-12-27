// Frost: two drops of ink that run into damp paper and freeze along its fibres.
//
// - `u[3] = (first drop x, y from the lower left corner 0 to 1, second drop x, y)`.
// - `u[4] = (size of a drop in short sides, strength, how much the edge fingers, how soft it is)`.
// - Palette: 0.3 the paper, 0.7 and 1 the two inks, 0.85 their rim.
//
// The ink moves straight away from its drop, faster along the fibres, and the
// speed at a place never changes: only the time runs slower and slower. So a
// pixel's ink is found by walking back towards the drop, and how much it has
// thinned out is the ratio of the speeds at both ends. Nothing is remembered
// between two frames, and the loop closes by itself.
//
// Two drawings are made once and kept: `VIDEORC_PASS_PAPER` (how fast ink runs,
// and the light on the fibres) and `VIDEORC_PASS_FINGERS` (eight tiles: the
// uneven edge of the four dyes of both drops, and over them a small soft copy of
// the paper for the walk).

/** The ink's lengths are in this many short sides of the picture. */
const float TANK = 1.35;
/** Half a tile of fingers, in sizes of a drop. */
const float REACH = 2.4;
/** The second picture: the tiles, and above them the small paper. */
const vec2 KEPT = vec2(768.0, 656.0);
const vec2 TILES = vec2(768.0, 384.0);
const vec2 SMALL = vec2(480.0, 270.0);

vec2 centered(vec2 uv) { return (uv - 0.5) * frame(); }

/** Two noises that stand still, for a little more than the price of one. */
vec2 twin(vec2 p, uint seed) {
  vec2 cell = floor(p);
  vec2 f = p - cell;
  vec2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  vec2 sum = vec2(0.0);
  for (int i = 0; i < 4; i++) {
    vec2 c = vec2(float(i & 1), float(i >> 1));
    uint bits = hashCell(cell + c, seed);
    vec2 near = f - c;
    vec2 part = mix(1.0 - w, w, c);
    sum += part.x * part.y * vec2(dot(random2(bits) * 2.0 - 1.0, near), dot(random2(hash(uvec2(bits, 7u))) * 2.0 - 1.0, near));
  }
  return sum;
}

#if defined(VIDEORC_PASS_PAPER)

/** How fast ink runs in x, and how high the paper is in y. `p` in short sides. */
vec2 fibres(vec2 p) {
  vec2 q = p + 0.03 * twin(p * 5.0, seedOf(5u));
  float threads = 0.0;
  for (int i = 0; i < 6; i++) {
    float turn = 2.4 * float(i) + 0.4;
    vec2 way = vec2(cos(turn), sin(turn));
    vec2 along = vec2(dot(way, q), way.x * q.y - way.y * q.x);
    vec2 n = twin(along * vec2(4.0, 90.0) + 17.0 * float(i), seedOf(6u));
    threads = max(threads, ramp(abs(n.x), 0.09, 0.0) * ramp(n.y, -0.1, 0.3));
  }
  vec2 cloud = vec2(0.0);
  vec2 at = p * 1.4;
  float part = 0.5;
  for (int i = 0; i < 9; i++) {
    at = vec2(0.8 * at.x - 0.6 * at.y, 0.6 * at.x + 0.8 * at.y) * 1.8 + 3.7;
    cloud += part * twin(at, seedOf(7u));
    part *= 0.85;
  }
  return vec2(max(0.8 + 0.55 * cloud.x + 0.45 * threads, 0.1), 0.6 * threads + cloud.y);
}

void main() {
  vec2 p = centered(gl_FragCoord.xy / u[0].xy);
  // The light grazes the fibres: half a line of a 1080-line picture to each side.
  vec2 aside = vec2(-0.5, 0.5) * PX;
  vec2 here = fibres(p);
  float lean = fibres(p + aside).y - fibres(p - aside).y;
  float light = 1.0 + 0.035 * clamp(lean / PX * 0.02, -1.0, 1.0) + 0.02 * here.y;
  outColor = vec4(here, light, 1.0);
}

#elif defined(VIDEORC_PASS_FINGERS)

vec2 fingers(vec2 p, float dye, float drop) {
  vec2 q = p + 31.0 * floor(dye * 0.5) + 57.0 * drop;
  bool other = mod(dye, 2.0) > 0.5;
  return mix(0.1, 1.5, u[4].z)
    * (twin(q * 1.3 + (other ? 21.0 : 0.0), seedOf(1u)) + 0.6 * twin(q * 3.1 + (other ? 53.0 : 0.0), seedOf(2u)));
}

uniform sampler2D t0;

/** Per tile: where the ink of a place came from in xy, and how much it is squeezed
 *  in z. Above: how fast ink runs in a wider piece of paper. */
void main() {
  if (gl_FragCoord.y > TILES.y + 1.0) {
    vec2 uv = (gl_FragCoord.xy - vec2(0.0, TILES.y + 2.0)) / SMALL;
    float sum = 0.0;
    for (int i = 0; i < 16; i++) {
      vec2 off = (vec2(float(i & 3), float(i >> 2)) - 1.5) / 4.0;
      sum += textureLod(t0, clamp(uv + off / SMALL, 0.0, 1.0), 0.0).x;
    }
    outColor = vec4(sum / 16.0, 0.0, 0.0, 1.0);
    return;
  }
  vec2 at = gl_FragCoord.xy / TILES * vec2(4.0, 2.0);
  vec2 tile = floor(at);
  vec2 p = (at - tile - 0.5) * 2.0 * REACH;
  vec2 moved = fingers(p, tile.x, tile.y);
  vec2 x = vec2(0.01, 0.0);
  vec2 dx = (fingers(p + x.xy, tile.x, tile.y) - fingers(p - x.xy, tile.x, tile.y)) / 0.02;
  vec2 dy = (fingers(p + x.yx, tile.x, tile.y) - fingers(p - x.yx, tile.x, tile.y)) / 0.02;
  outColor = vec4(moved, (1.0 + dx.x) * (1.0 + dy.y) - dx.y * dy.x, 1.0);
}

#else

uniform sampler2D t0;
uniform sampler2D t1;

/** The time the ink has run at an age of 0 to 1, and in y how much of it the dry edge missed. */
vec2 ran(float age) {
  float whole = 2.5667 * (1.0 - exp(-3.6 * age));
  float t = clamp((age - 0.15) / 0.65, 0.0, 1.0);
  return vec2(whole, t * t * t * (6.7108 + t * (-13.9163 + t * (10.7919 - 3.0213 * t))));
}

const int STEPS = 10;
/** How much paler the ink is on a fibre, where it runs faster. */
const float FIBRE = 1.7;

/** How fast ink runs around a place of the picture. */
float smallPaper(vec2 uv) {
  return textureLod(t1, (clamp(uv * SMALL, vec2(0.5), SMALL - 0.5) + vec2(0.0, TILES.y + 2.0)) / KEPT, 0.0).x;
}

/** Where a drop falls, in short sides from the middle, and its size. An upright
 *  picture has it nearer to the middle, and larger. */
vec3 dropAt(vec2 place) {
  place = mix(vec2(0.5), place, min(vec2(0.6 * frame().x, 1.25 / frame().y), vec2(1.0)));
  return vec3(centered(place), u[4].x * min(0.7 + 0.3 * frame().y, 1.25));
}

/** What ink `drop` leaves of the paper's light, as a logarithm. */
vec3 stain(vec2 p, vec2 place, float drop, float age, vec3 sheet, vec3 core, vec3 rim, float height, float speed) {
  float there = ramp(age, 0.0, 0.01) - ramp(age, 0.48, 0.8);
  if (there <= 0.0) return vec3(0.0);
  vec3 at0 = dropAt(place);
  float size = at0.z / TANK;
  vec2 away = (p - at0.xy) / TANK;
  float far = length(away);
  vec2 time = ran(age);
  // Nothing has run farther than this.
  if (far > size * 1.9 + 0.17 * time.x) return vec3(0.0);
  vec2 way = away / max(far, 1e-5);
  float grown = 0.1 + 0.9 * ramp(age, 0.0, 0.05);
  float blur = 0.09 + 0.5 * u[4].w * u[4].w + 0.6 * (1.0 - grown) + texel() / at0.z;
  vec3 seen = vec3(0.0);
  float r = far * (1.0 - 0.09 * height);
  float before = 0.0;
  float pace_ = speed;
  // The four dyes, the slowest first: it is the first to arrive.
  int dye = 3;
  float was = -1.0;
  float rWas = r;
  for (int i = 0; i <= STEPS; i++) {
    // Always the same places on the way back, so nothing boils as time goes on.
    float at = i == 0 ? 0.0 : 2.45 * pow(float(i) / float(STEPS), 1.3);
    if (i > 0) {
      r *= exp(-(at - before) * pace_ / (1.0 + 9.0 * r * r));
      // In the wet middle all fibres carry alike, or one of them would cut the drop in two.
      pace_ = mix(0.85, smallPaper((at0.xy + way * r * TANK) / frame() + 0.5), ramp(r, 0.2 * size, 1.1 * size));
    }
    float dry = 0.92 * (1.0 - ramp(1.0 - r / size, 0.02, 0.5)) * time.y;
    for (int k = 0; k < 4 && dye >= 0; k++) {
      float speedOf = dye == 0 ? 1.0 : dye == 1 ? 0.74 : dye == 2 ? 0.5 : 0.3;
      float open = time.x - dry - at / speedOf;
      if (open > 0.0 && i < STEPS) break;
      // Between the last two places.
      float part = 0.0;
      if (i > 0) {
        float dryWas = 0.92 * (1.0 - ramp(1.0 - rWas / size, 0.02, 0.5)) * time.y;
        float openWas = max(time.x - dryWas - before / speedOf, 0.0);
        part = clamp(openWas / max(openWas - open, 1e-5), 0.0, 1.0);
      }
      float r0 = mix(rWas, r, part);
      vec2 q = way * r0 / size;
      vec2 tile = (clamp(q / (2.0 * REACH) + 0.5, 0.01, 0.99) + vec2(float(dye), drop)) * vec2(0.25, 0.5) * TILES / KEPT;
      vec3 finger = textureLod(t1, tile, 0.0).xyz;
      q += finger.xy;
      float squeezed = r0 * r0 / max(far * far, 1e-6) * pow(mix(was < 0.0 ? speed : was, pace_, part) / speed, FIBRE)
        * (1.0 + 9.0 * far * far) / (1.0 + 9.0 * r0 * r0) * abs(finger.z);
      float deep = length(q) - grown;
      float density = mix(min(squeezed, 1.5), 0.16, 0.42 * ramp(-deep, 0.0, 0.6));
      float some = 9.0 * u[4].y * there * density * ramp(-deep - 0.15 * height, -blur, blur)
        * mix(1.6, 0.5, min(length(q), 1.0)) * (0.95 - 0.1 * height);
      seen += 0.5 * some * log(min(mix(rim, core, float(dye) / 3.0) / sheet, vec3(1.0)));
      dye--;
    }
    if (dye < 0) break;
    before = at;
    was = pace_;
    rWas = r;
  }
  return seen;
}

void main() {
  vec2 uv = gl_FragCoord.xy / u[0].xy;
  vec2 p = centered(uv);
  vec3 paper = textureLod(t0, uv, 0.0).xyz;
  float loop = u[0].z / u[2].x;
  vec3 sheet = palette(0.3);
  vec3 rim = palette(0.85);
  vec3 seen = stain(p, u[3].xy, 0.0, fract(loop + 0.18), sheet, palette(0.7), rim, paper.y, paper.x)
    + stain(p, u[3].zw, 1.0, fract(loop + 0.83), sheet, palette(1.0), rim, paper.y, paper.x);
  present(sheet * paper.z * exp(seen));
}

#endif
