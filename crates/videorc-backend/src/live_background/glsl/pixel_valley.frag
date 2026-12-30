// Pixel Valley: a small evening landscape in big square pixels.
//
// Passes: VIDEORC_PASS_FIELD paints the landscape, one texel for each of its
// squares (`sizes::pixel_valley_field_size`: 120 on the picture's short side);
// the default pass draws the squares up (t0) with sharp edges at any size.
//
// - `u[3..12]`: the colours, four in a row, each one sRGB number (0xffd9a0).

/** Squares on the short side of the picture. */
const float SQUARES = 120.0;

#ifdef VIDEORC_PASS_FIELD
const int SKY = 0;
const int STAR = 7;
const int SUN = 8;
const int SUN_HALO = 9;
const int CLOUD = 10;
const int CLOUD_TOP = 11;
const int CLOUD_FOOT = 12;
const int MOUNTAIN = 13;
const int SNOW = 14;
const int RIDGE = 15;
const int RIDGE_EDGE = 16;
const int HILL = 17;
const int HILL_EDGE = 18;
const int FAR_PINE = 19;
const int PINE = 20;
const int PINE_LIT = 21;
const int TRUNK = 22;
const int WATER_NEAR = 23;
const int WATER_FAR = 24;
const int WATER_SUN = 25;
const int WATER_GLINT = 26;
const int SHORE = 27;
const int BANK = 28;
const int BANK_EDGE = 29;
const int WALL = 30;
const int ROOF = 31;
const int WINDOW = 32;
const int WINDOW_DIM = 33;

/** A colour of the look, in linear light. */
vec3 ink(int index) {
  uint bits = uint(u[3 + index / 4][index % 4]);
  vec3 color = vec3(uvec3(bits >> 16, bits >> 8, bits) & 255u) / 255.0;
  return mix(color / 12.92, pow((color + 0.055) / 1.055, vec3(2.4)), step(0.04045, color));
}

/** A soft random line, 0 to 1. */
float skyline(float x, int throwing) {
  float cell = floor(x);
  float f = x - cell;
  return mix(dice(int(cell), throwing), dice(int(cell) + 1, throwing), f * f * (3.0 - 2.0 * f));
}

/** Half the width of a pine `up` squares above its foot. */
float pineSide(float up, float height) {
  return floor((height - up) * 0.3 * (1.15 - 0.1 * float(int(up) % 5)));
}

// Many of these numbers are whole. Where one is rounded down after a division,
// it is taken half a square further, so that no chip lands on the wrong side.
void main() {
  float x = floor(gl_FragCoord.x);
  float y = floor(gl_FragCoord.y);
  ivec2 cell = ivec2(int(x), int(y));
  vec2 size = u[1].xy / min(u[1].x, u[1].y) * SQUARES;
  float loop = u[0].z / u[2].x;
  // A taller picture has more sky; the land stays as high as it is.
  float tall = (size.y - 46.0) / 74.0;

  float band = (y - 45.5) / (11.0 * tall);
  int own = int(clamp(floor(band), 0.0, 6.0));
  bool woven = own < 6 && band > 0.0 && fract(band) > 0.72 && ((cell.x + cell.y) & 1) == 0;
  vec3 light = ink(SKY + (woven ? own + 1 : own));

  if (y > 46.5 + 42.0 * tall && dice(cell, 1) < 0.006) {
    float twinkle = 0.5 + 0.5 * sin(TAU * (loop + dice(cell, 2)));
    light = mix(light, ink(STAR), 0.25 + 0.6 * twinkle);
  }

  float sunX = floor(0.7045 * size.x);
  vec2 fromSun = vec2(x - sunX, y - 60.0);
  float sun = dot(fromSun, fromSun);
  if (sun < 196.0) light = ink(SUN);
  else if (sun < 289.0) light = mix(light, ink(SUN_HALO), 0.5);

  // Five clouds drift by, each one again 160 squares behind itself.
  for (int i = 0; i < 5; i++) {
    float row = float(i);
    float wide = 17.0 + 9.0 * dice(i, 3);
    float drift = x - floor((loop + 2.0 * dice(i, 4)) * 160.0);
    float across = drift - 160.0 * floor((drift + 0.5) / 160.0) - 80.0;
    float up = y - floor(46.25 + (52.0 - 7.5 * row) * tall);
    float edge = across / wide;
    float top = floor((3.0 + 2.5 * sin(across * 0.23 + row * 2.0) + 1.5 * sin(across * 0.51 + row))
      * (1.0 - edge * edge));
    if (abs(across) < wide && up >= 0.0 && up <= top) {
      light = ink(up < 1.0 ? CLOUD_FOOT : up >= top ? CLOUD_TOP : CLOUD);
    }
  }

  float mountain = 52.0 + floor(26.0 * skyline(x * 0.022 + 4.0, 10) + 7.0 * skyline(x * 0.09, 11)
    + 2.0 * dice(cell.x / 2, 12));
  if (y < mountain) {
    bool snow = mountain > 70.0 && y > mountain - 1.0 - 6.0 * skyline(x * 0.12, 13);
    light = ink(snow ? SNOW : MOUNTAIN);
  }
  float ridge = 44.0 + floor(17.0 * skyline(x * 0.035 + 9.0, 14) + 4.0 * skyline(x * 0.14, 15));
  if (y < ridge) light = ink(y >= ridge - 1.0 ? RIDGE_EDGE : RIDGE);
  float hill = 36.0 + floor(10.0 * skyline(x * 0.03 + 21.0, 16) + 2.0 * skyline(x * 0.2, 17));
  if (y < hill) light = ink(y >= hill - 1.0 ? HILL_EDGE : HILL);

  int place = cell.x / 9;
  if (dice(place, 22) < 0.75) {
    float height = 11.0 + floor(8.0 * dice(place, 20));
    float up = y - 31.0;
    if (up >= 0.0 && up < height && abs(x - float(place) * 9.0 - 4.0) <= pineSide(up, height)) {
      light = ink(FAR_PINE);
    }
  }

  float shore = 26.0 + floor(2.0 * skyline(x * 0.05, 30));
  if (y < shore) {
    light = mix(ink(WATER_NEAR), ink(WATER_FAR), clamp((y - 4.0) / 24.0, 0.0, 1.0));
    // Short strokes, thrown again eight times a loop, each row at its own moment.
    int moment = int(floor(loop * 8.0 + dice(cell.y, 32)));
    float stroke = dice(ivec2((cell.x + 3 * cell.y) / 5, cell.y), 33 + (moment & 7));
    if (abs(x - sunX) < 3.0 + 0.45 * (shore - y) && stroke < 0.62) light = ink(WATER_SUN);
    else if (stroke < 0.07) light = ink(WATER_GLINT);
    if (y >= shore - 1.0) light = ink(SHORE);
  }

  // A cabin on the far shore, with its lamps lit.
  float cabinX = floor(0.208 * size.x);
  vec2 cabin = vec2(x - cabinX, y - 26.0);
  if (cabin.y >= 0.0 && cabin.y < 7.0 && cabin.x >= 0.0 && cabin.x < 13.0) {
    bool pane = cabin.y >= 2.0 && cabin.y < 5.0;
    light = ink(WALL);
    if (pane && cabin.x >= 3.0 && cabin.x < 6.0) light = ink(WINDOW);
    if (pane && cabin.x >= 8.0 && cabin.x < 11.0) light = ink(WINDOW_DIM);
  }
  if (cabin.y >= 7.0 && cabin.y < 12.0 && abs(cabin.x - 6.0) <= 8.0 - 1.5 * (cabin.y - 7.0)) {
    light = ink(ROOF);
  }

  // The near pines leave the middle open, and the view to the cabin.
  place = cell.x / 14;
  float middle = float(place) * 14.0 + 7.0;
  float open = clamp(1.0 - abs(middle - 0.5 * size.x) / (0.328 * size.x), 0.0, 1.0);
  if (dice(place + 50, 22) < mix(0.95, 0.1, open) && abs(middle - cabinX - 6.0) > 7.0) {
    float height = 20.0 + floor(8.0 * dice(place + 50, 20));
    float up = y - 12.0 - floor(5.0 * dice(place + 50, 21));
    float side = pineSide(up, height);
    float across = x - middle;
    if (up >= 0.0 && up < height && abs(across) <= side) {
      light = ink(across > 0.0 && across >= side ? PINE_LIT : PINE);
    }
    if (up < 0.0 && across == 0.0) light = ink(TRUNK);
  }

  float bank = 9.0 + floor(5.0 * skyline(x * 0.06 + 3.0, 40) + 2.0 * dice(cell.x, 41));
  if (y < bank) light = ink(y >= bank - 1.0 ? BANK_EDGE : BANK);

  vec3 shown = mix(light * 12.92, 1.055 * pow(light, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, light));
  outColor = vec4(shown * (1.0 - u[1].z), 1.0);
}
#else
uniform sampler2D t0;

void main() {
  // Between two squares their colours mix over one render pixel, no more.
  float square = shortSide() / SQUARES;
  vec2 at = gl_FragCoord.xy / square;
  vec2 corner = floor(at + 0.5);
  at = corner + clamp((at - corner) * square, -0.5, 0.5);
  outColor = vec4(texture(t0, at / vec2(textureSize(t0, 0))).rgb, 1.0);
}
#endif
