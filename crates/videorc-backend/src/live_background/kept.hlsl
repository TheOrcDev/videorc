// Canyon and Frost (`steps.rs`), after `looped.hlsl` in one source,
// with the porting rules of `d3d11.hlsl`. Same drawing and order as the GLSL;
// each name carries its design's.

// ---------------------------------------------------------------- Canyon
// Canyon: a walk through a narrow slot of sandstone, with the sun on the far wall.
//
// - `u[3] = (where the way leads, across and up, 0 to 1; how far it is until
//   the walk repeats; haze)`.
// - Palette: 0 the sand, 0.35 the stone, 0.7 the sky, 1 the sun.
//
// The water cut a way that swings from side to side, more or less at each
// height, so both walls are a middle and a width for each height and depth.
// That never changes, and neither does the light: it is worked out once.
// `First` and twice `Bounce` follow the light from
// wall to wall in a small map, and `Walls` keeps all that a frame
// reads in three stripes, one above the other: the middle, the width and the
// sun on both walls; the light on the left wall; and that on the right one.
// `Shape` finds the walls roughly each frame, so that the last
// pass starts its steps right in front of them.

static const float CANYON_HIGH = 4.0;

static const float3 CANYON_SUN = float3(-0.5, 1.0, 0.3);
static const float2 CANYON_STRIPE = float2(512.0, 256.0);

float canyonBay() { return u[3].z; }

/** The middle of the way at a height and depth. */
float canyonMiddle(float y, float z)
{
    float a = TAU * z / canyonBay() + 2.83;
    return min(0.25 * canyonBay(), 1.0)
        * (0.62 * sin(a + 0.5 * y) + 0.3 * sin(2.0 * a - 1.1 * y + 1.0) + 0.13 * sin(3.0 * a + 2.3 * y + 0.7 * sin(1.7 * y + a)));
}

float canyonWidth(float y, float z)
{
    float a = TAU * z / canyonBay() + 2.83;
    return 0.6 - 0.07 * y + 0.17 * sin(2.0 * a + 1.9 * y + 2.0) + 0.1 * sin(3.0 * a - 3.3 * y) + 0.05 * sin(5.0 * a + 5.7 * y);
}

/** How deep a place is in the stone; less than 0 between the walls. */
float canyonInStone(float3 p) { return abs(p.x - canyonMiddle(p.y, p.z)) - canyonWidth(p.y, p.z); }

float3 canyonSkyLight() { return 5.0 * palette(0.7, 4); }

/** How much of the sun gets to a place. */
float canyonSunAt(float3 p)
{
    float open = 1.0;
    [loop] for (int i = 1; i < 24; i++)
    {
        float up = (CANYON_HIGH - p.y) * pow(float(i) / 24.0, 1.5);
        open = min(open, 0.5 - canyonInStone(p + up * CANYON_SUN) / (0.12 * up + 0.02));
    }
    return clamp(open, 0.0, 1.0);
}

static const int CANYON_RAYS = 220;

/** The way out of the wall that a ray meets, and how far that is. No way out: the open sky. */
float4 canyonMeet(float3 o, float3 d)
{
    float t = 0.004;
    float before = t;
    float last = d.y < 0.0 ? -o.y / d.y : (CANYON_HIGH - o.y) / max(d.y, 1e-4);
    float back = 0.0;
    [loop] for (int i = 0; i < 70; i++)
    {
        float deep = canyonInStone(o + d * t);
        if (back > 0.0)
        {
            back *= 0.5;
            if (back < 1e-3 * (1.0 + t)) break;
            if (deep > 0.0)
            {
                t -= back;
            }
            else
            {
                before = t;
                t += back;
            }
        }
        else if (deep > 0.0)
        {
            back = 0.5 * (t - before);
            t -= back;
        }
        else if (t >= last)
        {
            return float4(0.0, d.y < 0.0 ? 1.0 : 0.0, 0.0, last);
        }
        else
        {
            before = t;
            t = min(t + max(-0.5 * deep, 0.01 * (1.0 + t)), last);
        }
    }
    float3 p = o + d * before;
    float2 e = float2(0.004, 0.0);
    float3 n = -float3(canyonInStone(p + e.xyy) - canyonInStone(p - e.xyy), canyonInStone(p + e.yxy) - canyonInStone(p - e.yxy),
        canyonInStone(p + e.yyx) - canyonInStone(p - e.yyx));
    return float4(normalize(n), before);
}

/** The place on the wall that a texel of the map stands for, and which way it looks. */
void canyonPlaceOf(float2 frag, out float3 p, out float3 n)
{
    float2 uv = frag / u[0].xy;
    float y = max(frac(2.0 * uv.x), 0.02) * CANYON_HIGH;
    float z = uv.y * canyonBay();
    float3 d = float3(uv.x < 0.5 ? -1.0 : 1.0, 0.0, 0.0);
    p = float3(canyonMiddle(y, z), y, z);
    float4 hit = canyonMeet(p, d);
    n = dot(hit.xyz, hit.xyz) == 0.0 ? -d : hit.xyz;
    p += d * hit.w + n * 0.004;
}

/** Ray `i` of all that leave a wall, turned by `own`. */
float3 canyonRay(int i, float3 n, float own)
{
    float3 a = normalize(cross(n, float3(0.31, 0.2, 0.93)));
    float3 b = cross(n, a);
    float r = (float(i) + 0.5) / float(CANYON_RAYS);
    float turned = float(i) * 2.399963 + own;
    return n * sqrt(1.0 - r) + sqrt(r) * (a * cos(turned) + b * sin(turned));
}

/** The light straight from the sky, and in w how much of the sun. */
float4 canyonPassFirst(float2 frag)
{
    float3 p;
    float3 n;
    canyonPlaceOf(frag, p, n);
    float own = TAU * random1(hash(uint2(frag)));
    float sum = 0.0;
    [loop] for (int i = 0; i < CANYON_RAYS; i++)
    {
        float4 hit = canyonMeet(p, canyonRay(i, n, own));
        if (dot(hit.xyz, hit.xyz) == 0.0) sum += 1.0;
    }
    return float4(sum / float(CANYON_RAYS) * canyonSkyLight(), canyonSunAt(p));
}

/** What a wall or the sand at `q` sends on: the light it got, and the sun. */
float3 canyonSentOn(float3 q, float3 n)
{
    float4 light = t0.SampleLevel(s0, flipUv(float2(clamp(q.y / CANYON_HIGH, 0.02, 0.98) * 0.5 + (q.x < canyonMiddle(q.y, q.z) ? 0.0 : 0.5), frac(q.z / canyonBay()))), 0.0);
    float3 ground = n.y > 0.9 && q.y < 0.01 ? paletteStart() : palette(0.35, 4);
    return ground * (light.rgb + 16.0 * paletteEnd(4) * max(dot(n, normalize(CANYON_SUN)), 0.0) * light.w);
}

/** The light from the sky and from the walls around. */
float4 canyonPassBounce(float2 frag)
{
    float3 p;
    float3 n;
    canyonPlaceOf(frag, p, n);
    float own = TAU * random1(hash(uint2(frag)));
    float3 sum = (0.0).xxx;
    [loop] for (int i = 0; i < CANYON_RAYS; i++)
    {
        float3 d = canyonRay(i, n, own);
        float4 hit = canyonMeet(p, d);
        if (dot(hit.xyz, hit.xyz) == 0.0)
        {
            sum += canyonSkyLight();
        }
        else
        {
            sum += canyonSentOn(p + d * hit.w, hit.xyz);
        }
    }
    return float4(sum / float(CANYON_RAYS), canyonSunAt(p));
}

/** The light on a wall, a little softened. `side`: 0 left, 1 right. */
float3 canyonSoftLight(float side, float y, float z)
{
    float2 off = 0.8 / u[4].xy;
    float3 sum = (0.0).xxx;
    for (int i = 0; i < 4; i++)
    {
        float2 at = float2(clamp(y / CANYON_HIGH, 0.02, 0.98) * 0.5, z) + off * (float2(float(i & 1), float(i >> 1)) * 2.0 - 1.0);
        sum += 0.25 * t0.SampleLevel(s0, flipUv(float2(clamp(at.x, 0.5 / u[4].x, 0.5 - 0.5 / u[4].x) + 0.5 * side, frac(at.y))), 0.0).rgb;
    }
    return sum;
}

float4 canyonPassWalls(float2 frag)
{
    float2 at = floor(frag);
    float stripe = floor(at.y / CANYON_STRIPE.y);
    float z = at.x / (CANYON_STRIPE.x - 1.0);
    float y = (at.y - stripe * CANYON_STRIPE.y) / (CANYON_STRIPE.y - 1.0) * CANYON_HIGH;
    if (stripe > 0.5)
    {
        return float4(canyonSoftLight(stripe - 1.0, y, z), 1.0);
    }
    float wide = canyonWidth(y, z * canyonBay());
    float center = canyonMiddle(y, z * canyonBay());
    return float4(center, wide, canyonSunAt(float3(center - wide + 0.004, y, z * canyonBay())), canyonSunAt(float3(center + wide - 0.004, y, z * canyonBay())));
}

float4 canyonFromMap(float which, float y, float z)
{
    float2 at = float2(frac(z / canyonBay()), clamp(y / CANYON_HIGH, 0.0, 1.0)) * (CANYON_STRIPE - 1.0) + 0.5;
    return t0.SampleLevel(s0, flipUv((at + float2(0.0, which * CANYON_STRIPE.y)) / (CANYON_STRIPE * float2(1.0, 3.0))), 0.0);
}

/** As `inStone`, out of the map. */
float canyonDeepAt(float3 p)
{
    float2 wall = canyonFromMap(0.0, p.y, p.z).xy;
    return abs(p.x - wall.x) - wall.y;
}

float canyonLens() { return lerp(0.55, 0.8, ramp(frame().y, 1.0, 1.6)); }

void canyonLook(float2 uv, out float3 eye, out float3 aim)
{
    float walked = u[0].z / u[2].x * canyonBay();
    eye = float3(canyonMiddle(1.1, walked), 1.1, walked);
    aim = float3((uv - u[3].xy) * frame() / canyonLens(), 1.0);
    aim.x += (canyonMiddle(1.1, walked + 2.5) - eye.x) / 2.5;
}

/** How near the walls are: 1 / the distance, a little too near. */
float4 canyonPassShape(float2 frag)
{
    float3 eye;
    float3 aim;
    canyonLook(frag / u[0].xy, eye, aim);
    float t = 0.004;
    float last = aim.y < 0.0 ? -eye.y / aim.y : (CANYON_HIGH - eye.y) / max(aim.y, 1e-4);
    float before = t;
    [loop] for (int i = 0; i < 60; i++)
    {
        float deep = canyonDeepAt(eye + aim * t);
        if (deep > 0.0 || t >= last) break;
        before = t;
        t = min(t + max(-0.5 * deep, 0.012 * (1.0 + t)), last);
    }
    return float4(1.0 / max(before, 0.01), 0.0, 0.0, 1.0);
}

static const int CANYON_STEPS = 56;

/** Two noises of several sizes on a wall that repeats. `q.x` counts bays, `many` cells in each unit. */
float2 canyonCloud(float2 q, float2 many, int sizes, float gain, uint seed, float2 print)
{
    float2 sum = (0.0).xx;
    float weight = 1.0;
    float all = 0.0;
    [loop] for (int i = 0; i < sizes; i++)
    {
        float seen = detailFade(max(print.x * many.x / canyonBay(), print.y * many.y));
        if (seen > 0.0)
        {
            float2 p = q * many;
            float2 cell = floor(p);
            float2 f = p - cell;
            float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
            float2 part = (0.0).xx;
            for (int k = 0; k < 4; k++)
            {
                float2 c = float2(float(k & 1), float(k >> 1));
                float2 m = lerp(1.0 - w, w, c);
                uint bits = hashCell(float2(gmod(cell.x + c.x, many.x), cell.y + c.y), seed);
                part += m.x * m.y * float2(dot(random2(bits) * 2.0 - 1.0, f - c), dot(random2(hash(uint2(bits, 7u))) * 2.0 - 1.0, f - c));
            }
            sum += weight * seen * part;
        }
        all += weight;
        weight *= gain;
        many *= 2.0;
        seed += 7919u;
    }
    return sum / all;
}

/** What the eye gets from a wall or the sand at `p`, `far` along `d`. */
float3 canyonSeen(float3 p, float3 d, float far)
{
    float loop = TAU * (p.z - far) / canyonBay();
    float4 wall = canyonFromMap(0.0, p.y, p.z);
    float aside = p.x - wall.x;
    bool sand = p.y < 0.004;
    float2 e = float2(canyonBay() / CANYON_STRIPE.x, CANYON_HIGH / CANYON_STRIPE.y);
    float3 n = float3(0.0, 1.0, 0.0);
    if (!sand)
    {
        float2 up = canyonFromMap(0.0, p.y + e.y, p.z).xy - canyonFromMap(0.0, p.y - e.y, p.z).xy;
        float2 on = canyonFromMap(0.0, p.y, p.z + e.x).xy - canyonFromMap(0.0, p.y, p.z - e.x).xy;
        float side = aside < 0.0 ? -1.0 : 1.0;
        n = normalize(float3(-side, (side * up.x + up.y) / (2.0 * e.y), (side * on.x + on.y) / (2.0 * e.x)));
    }
    float3 way = normalize(d);
    float size = far * texel() / canyonLens();
    // The lens looks at what is some way off: the wall beside it is a little out of focus.
    float2 print = float2(size / max(abs(dot(way, n)), 0.02), size) + 0.0025 * max(1.0 - 0.4 * far, 0.0);
    // The sand has the light of both walls.
    float right = sand ? ramp(aside, -0.6, 0.6) : step(0.0, aside);
    float3 light = (0.0).xxx;
    if (right < 1.0) light += (1.0 - right) * canyonFromMap(1.0, p.y, p.z).rgb;
    if (right > 0.0) light += right * canyonFromMap(2.0, p.y, p.z).rgb;
    float open = sand ? canyonSunAt(p) : aside < 0.0 ? wall.z : wall.w;
    float2 q = float2(p.z / canyonBay(), sand ? p.x : p.y);
    float focus = ramp(cos(loop - 0.4), 0.9, 0.2);
    if (sand)
    {
        float2 drift = canyonCloud(q, float2(28.0, 5.0), 4, 0.85, seedOf(1u), print);
        float2 grit = canyonCloud(q, float2(294.0, 95.0), 2, 0.9, seedOf(4u), print);
        float3 sun = 16.0 * paletteEnd(4) * max(dot(normalize(float3(0.5 * drift.x, 1.0, 0.5 * drift.y)), normalize(CANYON_SUN)), 0.0) * open;
        return paletteStart() * (1.0 + 0.7 * drift.x + 0.95 * focus * grit.y) * (3.0 * light + sun);
    }
    float3 sun = 16.0 * paletteEnd(4) * max(dot(n, normalize(CANYON_SUN)), 0.0) * open;
    float2 drift = canyonCloud(q, float2(4.0, 1.3), 4, 0.6, seedOf(1u), print);
    float2 grit = canyonCloud(q, float2(300.0, 44.0), 3, 0.9, seedOf(4u), print);
    float a = TAU * p.z / canyonBay();
    // Sand that the wind laid in beds: each has its thickness, its tilt and how hard it is.
    float bed = 2.6 * (p.y + 0.16 * sin(4.3 * p.y) + 0.1 * p.x + 0.12 * sin(a + 1.0) + 0.14 * drift.x);
    float cell = floor(bed);
    float in_ = bed - cell;
    float3 own = random3(hashCell(float2(cell, 0.0), seedOf(2u)));
    float thin = (in_ + (own.x - 0.5) * 1.4 * sin(a + 6.28 * own.y)) * lerp(7.0, 22.0, own.z);
    float leaf = floor(thin);
    float at = thin - leaf;
    float3 one = random3(hashCell(float2(leaf, cell), seedOf(3u)));
    // In the narrow bend the nearest layers blend together.
    float relief = 1.0 - 0.86 * ramp(-sin(loop), 0.0, 0.65) * ramp(far, 2.3, 0.4);
    float worn = ramp(drift.y, -0.22, 0.26);
    float fine = detailFade(print.y * 2.6 * lerp(7.0, 22.0, own.z)) * (0.15 + worn) * relief;
    // A hard one stands out: light on its upper edge and shade under it.
    float ledge = fine * (one.x - 0.5) * (exp(-9.0 * at) - exp(-9.0 * (1.0 - at)))
        + 1.2 * relief * (0.3 + worn) * (own.z - 0.5) * (exp(-16.0 * in_) - exp(-16.0 * (1.0 - in_)));
    light += sun * (1.0 + 0.7 * ledge);
    float3 stone = palette(0.35, 4) * (lerp(1.0, 0.86 + 0.28 * own.y, relief) + 0.22 * fine * (one.y - 0.5) + 0.3 * grit.x) * (1.0 + 0.4 * ledge);
    // The near wall is in the shade and only has the blue of the sky.
    float warm = (1.0 - exp(-0.4 * far)) * (aside > 0.0 ? 0.75 : 1.0);
    // The sand lights the foot of the walls.
    light *= (1.0 + 0.9 * exp(-1.6 * p.y)) * (0.4 + 0.6 * ramp(far, 0.3, 3.2));
    return stone * lerp((0.6 * dot(light, float3(0.2126, 0.7152, 0.0722)) + 0.04) * palette(0.7, 4), 2.5 * light, warm);
}

/** The same with the haze before it. `up`: it left through the top. */
float3 canyonHazed(float3 eye, float3 aim, float far, bool up)
{
    float3 light = up ? canyonSkyLight() : canyonSeen(eye + aim * far, aim, far);
    return lerp(1.2 * palette(0.7, 4), light, exp(-pow(far * 0.16 * u[3].w, 1.5)));
}

float4 canyonPassMain(float2 frag)
{
    float2 uv = frag / u[0].xy;
    float3 eye;
    float3 aim;
    canyonLook(uv, eye, aim);
    // The nearest that the rough pass found around this pixel.
    float2 e = 4.0 / u[0].xy;
    float near = max(t1.SampleLevel(s0, flipUv(uv), 0.0).x, max(max(t1.SampleLevel(s0, flipUv(uv + e), 0.0).x, t1.SampleLevel(s0, flipUv(uv - e), 0.0).x),
        max(t1.SampleLevel(s0, flipUv(uv + float2(e.x, -e.y)), 0.0).x, t1.SampleLevel(s0, flipUv(uv + float2(-e.x, e.y)), 0.0).x)));
    float t = 0.96 / near;
    float last = aim.y < 0.0 ? -eye.y / aim.y : (CANYON_HIGH - eye.y) / max(aim.y, 1e-4);
    float before = t;
    float size = texel() / canyonLens();
    float was = -1.0;
    float rim = 0.0;
    float cover = 0.0;
    bool out_ = false;
    [loop] for (int i = 0; i < CANYON_STEPS; i++)
    {
        // The wall begins half a pixel deep, so that an edge can cover any part of a pixel.
        float deep = canyonDeepAt(eye + aim * t) - 0.5 * size * t;
        if (deep > 0.0)
        {
            // Back to the face, between the last two places, until they are close to each other.
            for (int k = 0; k < 8 && t - before > 0.3 * size * t; k++)
            {
                float at = lerp(before, t, clamp(was / (was - deep), 0.05, 0.95));
                float there = canyonDeepAt(eye + aim * at) - 0.5 * size * at;
                if (there > 0.0)
                {
                    t = at;
                    deep = there;
                }
                else
                {
                    before = at;
                    was = there;
                }
            }
            t = lerp(before, t, was / (was - deep));
            break;
        }
        float part = clamp(1.0 + deep / (size * t), 0.0, 1.0);
        if (part > cover)
        {
            cover = part;
            rim = t;
        }
        if (t >= last)
        {
            out_ = aim.y >= 0.0;
            break;
        }
        was = deep;
        before = t;
        t = min(t + max(-0.6 * deep, 0.01 * (1.0 + t) * (1.0 + 0.06 * float(i))), last);
    }
    float3 light = canyonHazed(eye, aim, t, out_);
    if (cover > 0.02 && t - rim > 0.1 * rim) light = lerp(light, canyonHazed(eye, aim, rim, false), cover);
    return present(1.0 - exp(-0.9 * light), frag);
}

float4 CanyonFirstPs(LiveVsOutput input) : SV_Target
{
    return canyonPassFirst(gl(input.position));
}

float4 CanyonBouncePs(LiveVsOutput input) : SV_Target
{
    return canyonPassBounce(gl(input.position));
}

float4 CanyonWallsPs(LiveVsOutput input) : SV_Target
{
    return canyonPassWalls(gl(input.position));
}

float4 CanyonShapePs(LiveVsOutput input) : SV_Target
{
    return canyonPassShape(gl(input.position));
}

float4 CanyonPs(LiveVsOutput input) : SV_Target
{
    return canyonPassMain(gl(input.position));
}

// ---------------------------------------------------------------- Frost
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
// Two drawings are made once and kept: `Paper` (how fast ink runs,
// and the light on the fibres) and `Fingers` (eight tiles: the
// uneven edge of the four dyes of both drops, and over them a small soft copy of
// the paper for the walk).

/** The ink's lengths are in this many short sides of the picture. */
static const float FROST_TANK = 1.35;

/** Half a tile of fingers, in sizes of a drop. */
static const float FROST_REACH = 2.4;

/** The second picture: the tiles, and above them the small paper. */
static const float2 FROST_KEPT = float2(768.0, 656.0);

static const float2 FROST_TILES = float2(768.0, 384.0);
static const float2 FROST_SMALL = float2(480.0, 270.0);

float2 frostCentered(float2 uv) { return (uv - 0.5) * frame(); }

/** Two noises that stand still, for a little more than the price of one. */
float2 frostTwin(float2 p, uint seed)
{
    float2 cell = floor(p);
    float2 f = p - cell;
    float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    float2 sum = (0.0).xx;
    for (int i = 0; i < 4; i++)
    {
        float2 c = float2(float(i & 1), float(i >> 1));
        uint bits = hashCell(cell + c, seed);
        float2 near = f - c;
        float2 part = lerp(1.0 - w, w, c);
        sum += part.x * part.y * float2(dot(random2(bits) * 2.0 - 1.0, near), dot(random2(hash(uint2(bits, 7u))) * 2.0 - 1.0, near));
    }
    return sum;
}

/** How fast ink runs in x, and how high the paper is in y. `p` in short sides. */
float2 frostFibres(float2 p)
{
    float2 q = p + 0.03 * frostTwin(p * 5.0, seedOf(5u));
    float threads = 0.0;
    for (int i = 0; i < 6; i++)
    {
        float turn = 2.4 * float(i) + 0.4;
        float2 way = float2(cos(turn), sin(turn));
        float2 along = float2(dot(way, q), way.x * q.y - way.y * q.x);
        float2 n = frostTwin(along * float2(4.0, 90.0) + 17.0 * float(i), seedOf(6u));
        threads = max(threads, ramp(abs(n.x), 0.09, 0.0) * ramp(n.y, -0.1, 0.3));
    }
    float2 cloud = (0.0).xx;
    float2 at = p * 1.4;
    float part = 0.5;
    for (int i = 0; i < 9; i++)
    {
        at = float2(0.8 * at.x - 0.6 * at.y, 0.6 * at.x + 0.8 * at.y) * 1.8 + 3.7;
        cloud += part * frostTwin(at, seedOf(7u));
        part *= 0.85;
    }
    return float2(max(0.8 + 0.55 * cloud.x + 0.45 * threads, 0.1), 0.6 * threads + cloud.y);
}

float4 frostPassPaper(float2 frag)
{
    float2 p = frostCentered(frag / u[0].xy);
    // The light grazes the fibres: half a line of a 1080-line picture to each side.
    float2 aside = float2(-0.5, 0.5) * PX;
    float2 here = frostFibres(p);
    float lean = frostFibres(p + aside).y - frostFibres(p - aside).y;
    float light = 1.0 + 0.035 * clamp(lean / PX * 0.02, -1.0, 1.0) + 0.02 * here.y;
    return float4(here, light, 1.0);
}

float2 frostFingers(float2 p, float dye, float drop)
{
    float2 q = p + 31.0 * floor(dye * 0.5) + 57.0 * drop;
    bool other = gmod(dye, 2.0) > 0.5;
    return lerp(0.1, 1.5, u[4].z)
        * (frostTwin(q * 1.3 + (other ? 21.0 : 0.0), seedOf(1u)) + 0.6 * frostTwin(q * 3.1 + (other ? 53.0 : 0.0), seedOf(2u)));
}

/** Per tile: where the ink of a place came from in xy, and how much it is squeezed
 *  in z. Above: how fast ink runs in a wider piece of paper. */
float4 frostPassFingers(float2 frag)
{
    if (frag.y > FROST_TILES.y + 1.0)
    {
        float2 uv = (frag - float2(0.0, FROST_TILES.y + 2.0)) / FROST_SMALL;
        float sum = 0.0;
        [loop] for (int i = 0; i < 16; i++)
        {
            float2 off = (float2(float(i & 3), float(i >> 2)) - 1.5) / 4.0;
            sum += t0.SampleLevel(s0, flipUv(clamp(uv + off / FROST_SMALL, 0.0, 1.0)), 0.0).x;
        }
        return float4(sum / 16.0, 0.0, 0.0, 1.0);
    }
    float2 at = frag / FROST_TILES * float2(4.0, 2.0);
    float2 tile = floor(at);
    float2 p = (at - tile - 0.5) * 2.0 * FROST_REACH;
    float2 moved = frostFingers(p, tile.x, tile.y);
    float2 x = float2(0.01, 0.0);
    float2 dx = (frostFingers(p + x.xy, tile.x, tile.y) - frostFingers(p - x.xy, tile.x, tile.y)) / 0.02;
    float2 dy = (frostFingers(p + x.yx, tile.x, tile.y) - frostFingers(p - x.yx, tile.x, tile.y)) / 0.02;
    return float4(moved, (1.0 + dx.x) * (1.0 + dy.y) - dx.y * dy.x, 1.0);
}

/** The time the ink has run at an age of 0 to 1, and in y how much of it the dry edge missed. */
float2 frostRan(float age)
{
    float whole = 2.5667 * (1.0 - exp(-3.6 * age));
    float t = clamp((age - 0.15) / 0.65, 0.0, 1.0);
    return float2(whole, t * t * t * (6.7108 + t * (-13.9163 + t * (10.7919 - 3.0213 * t))));
}

static const int FROST_STEPS = 10;

/** How much paler the ink is on a fibre, where it runs faster. */
static const float FROST_FIBRE = 1.7;

/** How fast ink runs around a place of the picture. */
float frostSmallPaper(float2 uv)
{
    return t1.SampleLevel(s0, flipUv((clamp(uv * FROST_SMALL, (0.5).xx, FROST_SMALL - 0.5) + float2(0.0, FROST_TILES.y + 2.0)) / FROST_KEPT), 0.0).x;
}

/** Where a drop falls, in short sides from the middle, and its size. An upright
 *  picture has it nearer to the middle, and larger. */
float3 frostDropAt(float2 place)
{
    place = lerp((0.5).xx, place, min(float2(0.6 * frame().x, 1.25 / frame().y), (1.0).xx));
    return float3(frostCentered(place), u[4].x * min(0.7 + 0.3 * frame().y, 1.25));
}

/** What ink `drop` leaves of the paper's light, as a logarithm. */
float3 frostStain(float2 p, float2 place, float drop, float age, float3 sheet, float3 core, float3 rim, float height, float speed)
{
    float there = ramp(age, 0.0, 0.01) - ramp(age, 0.48, 0.8);
    if (there <= 0.0) return (0.0).xxx;
    float3 at0 = frostDropAt(place);
    float size = at0.z / FROST_TANK;
    float2 away = (p - at0.xy) / FROST_TANK;
    float far = length(away);
    float2 time = frostRan(age);
    // Nothing has run farther than this.
    if (far > size * 1.9 + 0.17 * time.x) return (0.0).xxx;
    float2 way = away / max(far, 1e-5);
    float grown = 0.1 + 0.9 * ramp(age, 0.0, 0.05);
    float blur = 0.09 + 0.5 * u[4].w * u[4].w + 0.6 * (1.0 - grown) + texel() / at0.z;
    float3 seen = (0.0).xxx;
    float r = far * (1.0 - 0.09 * height);
    float before = 0.0;
    float pace_ = speed;
    // The four dyes, the slowest first: it is the first to arrive.
    int dye = 3;
    float was = -1.0;
    float rWas = r;
    for (int i = 0; i <= FROST_STEPS; i++)
    {
        // Always the same places on the way back, so nothing boils as time goes on.
        float at = i == 0 ? 0.0 : 2.45 * pow(float(i) / float(FROST_STEPS), 1.3);
        if (i > 0)
        {
            r *= exp(-(at - before) * pace_ / (1.0 + 9.0 * r * r));
            // In the wet middle all fibres carry alike, or one of them would cut the drop in two.
            pace_ = lerp(0.85, frostSmallPaper((at0.xy + way * r * FROST_TANK) / frame() + 0.5), ramp(r, 0.2 * size, 1.1 * size));
        }
        float dry = 0.92 * (1.0 - ramp(1.0 - r / size, 0.02, 0.5)) * time.y;
        for (int k = 0; k < 4 && dye >= 0; k++)
        {
            float speedOf = dye == 0 ? 1.0 : dye == 1 ? 0.74 : dye == 2 ? 0.5 : 0.3;
            float open = time.x - dry - at / speedOf;
            if (open > 0.0 && i < FROST_STEPS) break;
            // Between the last two places.
            float part = 0.0;
            if (i > 0)
            {
                float dryWas = 0.92 * (1.0 - ramp(1.0 - rWas / size, 0.02, 0.5)) * time.y;
                float openWas = max(time.x - dryWas - before / speedOf, 0.0);
                part = clamp(openWas / max(openWas - open, 1e-5), 0.0, 1.0);
            }
            float r0 = lerp(rWas, r, part);
            float2 q = way * r0 / size;
            float2 tile = (clamp(q / (2.0 * FROST_REACH) + 0.5, 0.01, 0.99) + float2(float(dye), drop)) * float2(0.25, 0.5) * FROST_TILES / FROST_KEPT;
            float3 finger = t1.SampleLevel(s0, flipUv(tile), 0.0).xyz;
            q += finger.xy;
            float squeezed = r0 * r0 / max(far * far, 1e-6) * pow(lerp(was < 0.0 ? speed : was, pace_, part) / speed, FROST_FIBRE)
                * (1.0 + 9.0 * far * far) / (1.0 + 9.0 * r0 * r0) * abs(finger.z);
            float deep = length(q) - grown;
            float density = lerp(min(squeezed, 1.5), 0.16, 0.42 * ramp(-deep, 0.0, 0.6));
            float some = 9.0 * u[4].y * there * density * ramp(-deep - 0.15 * height, -blur, blur)
                * lerp(1.6, 0.5, min(length(q), 1.0)) * (0.95 - 0.1 * height);
            seen += 0.5 * some * log(min(lerp(rim, core, float(dye) / 3.0) / sheet, (1.0).xxx));
            dye--;
        }
        if (dye < 0) break;
        before = at;
        was = pace_;
        rWas = r;
    }
    return seen;
}

float4 frostPassMain(float2 frag)
{
    float2 uv = frag / u[0].xy;
    float2 p = frostCentered(uv);
    float3 paper = t0.SampleLevel(s0, flipUv(uv), 0.0).xyz;
    float loop = u[0].z / u[2].x;
    float3 sheet = palette(0.3, 5);
    float3 rim = palette(0.85, 5);
    float3 seen = frostStain(p, u[3].xy, 0.0, frac(loop + 0.18), sheet, palette(0.7, 5), rim, paper.y, paper.x)
        + frostStain(p, u[3].zw, 1.0, frac(loop + 0.83), sheet, palette(1.0, 5), rim, paper.y, paper.x);
    return present(sheet * paper.z * exp(seen), frag);
}

float4 FrostPaperPs(LiveVsOutput input) : SV_Target
{
    return frostPassPaper(gl(input.position));
}

float4 FrostFingersPs(LiveVsOutput input) : SV_Target
{
    return frostPassFingers(gl(input.position));
}

float4 FrostPs(LiveVsOutput input) : SV_Target
{
    return frostPassMain(gl(input.position));
}
