// Every room (`room.rs`), a port of `glsl/room.frag`: a sharp still with a few
// small films laid over it, and lights that swell and fade. The numbers in `u`
// and the pictures `t0` to `t5` are described there.

Texture2D t2 : register(t2);
Texture2D t3 : register(t3);
Texture2D t4 : register(t4);
Texture2D t5 : register(t5);

static const float ROOM_BLEND = 16.0;

float roomHash(float2 p)
{
    float3 q = frac(p.xyx * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}

float3 roomStraight(float3 c)
{
    return lerp(c / 12.92, pow(max((c + 0.055) / 1.055, 0.0), 2.4), step(0.04045, c));
}

float3 roomBent(float3 c)
{
    return lerp(c * 12.92, 1.055 * pow(max(c, 0.0), 1.0 / 2.4) - 0.055, step(0.0031308, c));
}

// The strip's colour at one of its pixels (BT.709, video range).
float3 roomFilm(float2 at)
{
    float y = 1.16438 * (t1.SampleLevel(s0, at / u[9].zw, 0.0).r - 16.0 / 255.0);
    float2 k = t2.SampleLevel(s0, at / u[9].zw, 0.0).rg - 128.0 / 255.0;
    return saturate(float3(y + 1.79274 * k.y, y - 0.21325 * k.x - 0.53291 * k.y, y + 2.1124 * k.x));
}

float4 RoomPs(LiveVsOutput input) : SV_Target
{
    float2 size = u[11].xy;
    // The room fills the view: what is too wide or too high is cut off evenly.
    float2 fill = u[0].xy / size;
    float2 at = 0.5 * size + (input.position.xy - 0.5 * u[0].xy) / max(fill.x, fill.y);
    float3 c = t0.Sample(s0, at / size).rgb;
    int films = int(u[11].z);
    [loop] for (int i = 0; i < films; i++)
    {
        float4 place = u[2 + i];
        float2 inside = at - place.xy;
        float2 beyond = place.zw - inside;
        if (min(min(inside.x, inside.y), min(beyond.x, beyond.y)) <= 0.0) continue;
        // An edge on the picture's own edge has nothing to go over into.
        float2 nearEdge = float2(place.x <= 0.0 ? ROOM_BLEND : inside.x, place.y <= 0.0 ? ROOM_BLEND : inside.y);
        float2 farEdge = float2(place.x + place.z >= size.x ? ROOM_BLEND : beyond.x, place.y + place.w >= size.y ? ROOM_BLEND : beyond.y);
        float share = saturate(min(min(nearEdge.x, nearEdge.y), min(farEdge.x, farEdge.y)) / ROOM_BLEND);
        // Never `i < 4 ? … : …`: HLSL reads both sides, one of them outside.
        uint film = uint(i);
        float start = u[8 + (film >> 2)][film & 3];
        // One pixel inside its own film, so that no neighbour shines in.
        float2 texel = clamp(inside, 1.0, place.zw - 1.0);
        c = lerp(c, roomFilm(float2(start, 0.0) + texel), share);
        break;
    }
    if (u[10].w > 0.0)
    {
        float2 uv = at / size;
        float3 light = roomStraight(c);
        if (u[10].x > 0.0) light += u[10].x * roomStraight(t3.SampleLevel(s0, uv, 0.0).rgb);
        if (u[10].y > 0.0) light += u[10].y * roomStraight(t4.SampleLevel(s0, uv, 0.0).rgb);
        if (u[10].z > 0.0) light += u[10].z * roomStraight(t5.SampleLevel(s0, uv, 0.0).rgb);
        c = roomBent(light);
    }
    c = c * (1.0 - u[1].z) + (roomHash(gl(input.position)) - 0.5) / 255.0;
    return float4(saturate(c), 1.0);
}
