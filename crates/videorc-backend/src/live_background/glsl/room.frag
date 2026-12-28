#version 300 es
// A room: a sharp still with a few small films laid over it, and lights that
// swell and fade (`room.rs` fills `u` and says what the pictures are).
//
// - `u[2..8]` = each film's place (x, y, width, height) in the room's picture,
//   counted in its pixels from the top left.
// - `u[8]`, `u[9].xy` = where each film begins in the strip, from its left.
// - `u[9].zw` = the strip's size.
// - `u[10] = (strength of the three lights, 1 when there is one)`.
// - `u[11] = (the room picture's size, how many films show, 0)`.
//
// `t0` the still, `t1` the strip's brightness, `t2` its two colours, `t3` to
// `t5` what each light adds. A light is added as light: on straight values, not
// on the bent ones a picture is kept in.
precision highp float;
precision highp int;

uniform vec4 u[16];
uniform sampler2D t0;
uniform sampler2D t1;
uniform sampler2D t2;
uniform sampler2D t3;
uniform sampler2D t4;
uniform sampler2D t5;
out vec4 color;

/** A film goes over into the still in this many pixels of the room's picture. */
const float BLEND = 16.0;

float hash(vec2 p) {
  vec3 q = fract(vec3(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

vec3 straight(vec3 c) {
  return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
}

vec3 bent(vec3 c) {
  return mix(c * 12.92, 1.055 * pow(max(c, 0.0), vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c));
}

/** The strip's colour at one of its pixels (BT.709, video range). */
vec3 film(vec2 at) {
  float y = 1.16438 * (textureLod(t1, at / u[9].zw, 0.0).r - 16.0 / 255.0);
  vec2 k = textureLod(t2, at / u[9].zw, 0.0).rg - 128.0 / 255.0;
  return clamp(vec3(y + 1.79274 * k.y, y - 0.21325 * k.x - 0.53291 * k.y, y + 2.1124 * k.x), 0.0, 1.0);
}

void main() {
  vec2 size = u[11].xy;
  vec2 pixel = vec2(gl_FragCoord.x, u[0].y - gl_FragCoord.y);
  // The room fills the view: what is too wide or too high is cut off evenly.
  vec2 fill = u[0].xy / size;
  vec2 at = 0.5 * size + (pixel - 0.5 * u[0].xy) / max(fill.x, fill.y);
  vec3 c = texture(t0, at / size).rgb;
  int films = int(u[11].z);
  for (int i = 0; i < films; i++) {
    vec4 place = u[2 + i];
    vec2 inside = at - place.xy;
    vec2 beyond = place.zw - inside;
    if (min(min(inside.x, inside.y), min(beyond.x, beyond.y)) <= 0.0) continue;
    // An edge on the picture's own edge has nothing to go over into.
    vec2 near = mix(inside, vec2(BLEND), lessThanEqual(place.xy, vec2(0.0)));
    vec2 far = mix(beyond, vec2(BLEND), greaterThanEqual(place.xy + place.zw, size));
    float share = clamp(min(min(near.x, near.y), min(far.x, far.y)) / BLEND, 0.0, 1.0);
    float start = i < 4 ? u[8][i] : u[9][i - 4];
    // One pixel inside its own film, so that no neighbour shines in.
    vec2 texel = clamp(inside, vec2(1.0), place.zw - 1.0);
    c = mix(c, film(vec2(start, 0.0) + texel), share);
    break;
  }
  if (u[10].w > 0.0) {
    vec2 uv = at / size;
    vec3 light = straight(c);
    if (u[10].x > 0.0) light += u[10].x * straight(textureLod(t3, uv, 0.0).rgb);
    if (u[10].y > 0.0) light += u[10].y * straight(textureLod(t4, uv, 0.0).rgb);
    if (u[10].z > 0.0) light += u[10].z * straight(textureLod(t5, uv, 0.0).rgb);
    c = bent(light);
  }
  c = c * (1.0 - u[1].z) + (hash(gl_FragCoord.xy) - 0.5) / 255.0;
  color = vec4(clamp(c, 0.0, 1.0), 1.0);
}
