// Every room (`room.rs`), a port of `glsl/room.frag`: a sharp still with a few
// small films laid over it, and lights that swell and fade. The numbers in `u`
// and the pictures `t0` to `t5` are described there.

namespace room {

constant float BLEND = 16.0;

inline float hash(float2 p) {
  float3 q = fract(float3(p.x, p.y, p.x) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

inline float3 straight(float3 c) {
  return mix(c / 12.92, pow((c + 0.055) / 1.055, float3(2.4)), step(0.04045, c));
}

inline float3 bent(float3 c) {
  return mix(c * 12.92, 1.055 * pow(max(c, 0.0), float3(1.0 / 2.4)) - 0.055, step(0.0031308, c));
}

/** The strip's colour at one of its pixels (BT.709, video range). */
inline float3 film(float2 at, float2 size, texture2d<float> bright, texture2d<float> colours, sampler s) {
  float y = 1.16438 * (bright.sample(s, at / size, level(0.0)).r - 16.0 / 255.0);
  float2 k = colours.sample(s, at / size, level(0.0)).rg - 128.0 / 255.0;
  return clamp(float3(y + 1.79274 * k.y, y - 0.21325 * k.x - 0.53291 * k.y, y + 2.1124 * k.x), 0.0, 1.0);
}

} // namespace room

fragment float4 room_main(float4 position [[position]],
                          constant float4* u [[buffer(0)]],
                          texture2d<float> t0 [[texture(0)]],
                          texture2d<float> t1 [[texture(1)]],
                          texture2d<float> t2 [[texture(2)]],
                          texture2d<float> t3 [[texture(3)]],
                          texture2d<float> t4 [[texture(4)]],
                          texture2d<float> t5 [[texture(5)]],
                          sampler s [[sampler(0)]]) {
  float2 size = u[11].xy;
  // The room fills the view: what is too wide or too high is cut off evenly.
  float2 fill = u[0].xy / size;
  float2 at = 0.5 * size + (position.xy - 0.5 * u[0].xy) / max(fill.x, fill.y);
  float3 c = t0.sample(s, at / size).rgb;
  int films = int(u[11].z);
  for (int i = 0; i < films; i++) {
    float4 place = u[2 + i];
    float2 inside = at - place.xy;
    float2 beyond = place.zw - inside;
    if (min(min(inside.x, inside.y), min(beyond.x, beyond.y)) <= 0.0) continue;
    // An edge on the picture's own edge has nothing to go over into.
    float2 near = select(inside, float2(room::BLEND), place.xy <= 0.0);
    float2 far = select(beyond, float2(room::BLEND), place.xy + place.zw >= size);
    float share = clamp(min(min(near.x, near.y), min(far.x, far.y)) / room::BLEND, 0.0, 1.0);
    float start = i < 4 ? u[8][i] : u[9][i - 4];
    // One pixel inside its own film, so that no neighbour shines in.
    float2 texel = clamp(inside, float2(1.0), place.zw - 1.0);
    c = mix(c, room::film(float2(start, 0.0) + texel, u[9].zw, t1, t2, s), share);
    break;
  }
  if (u[10].w > 0.0) {
    float2 uv = at / size;
    float3 light = room::straight(c);
    if (u[10].x > 0.0) light += u[10].x * room::straight(t3.sample(s, uv, level(0.0)).rgb);
    if (u[10].y > 0.0) light += u[10].y * room::straight(t4.sample(s, uv, level(0.0)).rgb);
    if (u[10].z > 0.0) light += u[10].z * room::straight(t5.sample(s, uv, level(0.0)).rgb);
    c = room::bent(light);
  }
  float2 corner = float2(position.x, u[0].y - position.y);
  c = c * (1.0 - u[1].z) + (room::hash(corner) - 0.5) / 255.0;
  return float4(clamp(c, 0.0, 1.0), 1.0);
}
