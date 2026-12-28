// Canyon, Cloudbank and Frost (`steps.rs`), after `looped.hlsl` in one source,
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

// ---------------------------------------------------------------- Cloudbank
// Cloudbank: under a heavy layer of cloud, with a low sun that lights its edges.
//
// - `u[3] = (where the lightest place under the cloud is, across and up, 0 to 1;
//   how large the clouds are; how rough their billows are)`.
// - `u[4] = (the sun, across and up, 0 to 1; how much it stands behind; haze)`.
// - Palette: 0 the shade, 0.35 the air in the light, 0.7 the dull air, 1 the sun.
//
// The cloud never changes its shape, only its place, so all of that is worked
// out once. `Bump` makes round billows, `Mass` the
// large masses, and `Volume` how much cloud the light has to
// cross. `Roof` then looks at the layer from below on three
// slants, for the left, the middle and the right of the picture, and keeps how
// deep it hangs there and its light. A frame walks to that surface and never
// into the cloud: `Shape` finds it roughly, `Look`
// exactly, with one read for each step, and the last pass smooths the stairs
// on its edges.
//
// Billows from the distance to the nearest of many points: Steven Worley, "A
// Cellular Texture Basis Function", SIGGRAPH 1996. Long steps where nothing is
// near: John C. Hart, "Sphere Tracing", The Visual Computer 12, 1996. Light
// that bounces as light that crosses less cloud: Magnus Wrenninge and others,
// "Oz: The Great and Volumetric", SIGGRAPH 2013.

static const float CLOUDBANK_LENS = 1.7;

/** The shape's floors: this wide and deep seen from above, so many of them, in 8 columns. */
static const float CLOUDBANK_FLOOR = 64.0;

static const float CLOUDBANK_FLOORS = 32.0;

/** All of them in one picture. */
static const float2 CLOUDBANK_BODY = float2(512.0, 256.0);

/** The picture that a frame reads: the shape, the light in it and the billows. */
static const float2 CLOUDBANK_VOLUME = float2(1536.0, 512.0);

float cloudbankEyeLine() { return u[3].y; }

float3 cloudbankLookOf(float2 uv) { return normalize(float3((uv - float2(0.5, cloudbankEyeLine())) * frame(), CLOUDBANK_LENS)); }

float3 cloudbankSunWay()
{
    float2 at = (u[4].xy - float2(0.5, cloudbankEyeLine())) * frame();
    return normalize(float3(at.x, min(at.y, 0.12), lerp(-0.6, CLOUDBANK_LENS, u[4].z)));
}

/** A place in the body, 2 wide, 1 high and 2 deep, as a texel and a floor. */
float3 cloudbankSpot(float3 p)
{
    float2 across = p.xz * 0.5 + 0.5;
    across -= floor(across);
    return float3(0.5 + min(across, (0.9999).xx) * (CLOUDBANK_FLOOR - 1.0), (CLOUDBANK_FLOORS - 1.0) * clamp(p.y, 0.0, 0.9999));
}

/** Each texel holds two floors in a row, so one read is enough. */
float2 cloudbankInFloors(Texture2D from, float3 at, float tile, float2 corner, float2 all)
{
    float low = floor(at.z);
    float4 two = from.SampleLevel(s0, flipUv((corner + at.xy + float2(gmod(low, 8.0), floor(low / 8.0)) * tile) / all), 0.0);
    return lerp(two.xz, two.yw, at.z - low);
}

/** The place in the body that a texel of the floors stands for. */
float3 cloudbankPlaceOf(float2 at)
{
    float2 tile = floor(at / CLOUDBANK_FLOOR);
    float2 across = (at - tile * CLOUDBANK_FLOOR) / (CLOUDBANK_FLOOR - 1.0) * 2.0 - 1.0;
    return float3(across.x, (tile.x + tile.y * 8.0) / (CLOUDBANK_FLOORS - 1.0), across.y);
}

/** The map: three of them side by side, as seen from the left, the middle and the right, each in three sizes. */
static const float2 CLOUDBANK_ROOF = float2(3072.0, 768.0);

/** A size's corner, and how many texels it is across and deep. */
float4 cloudbankLeafOf(float level)
{
    return level < 0.5 ? float4(0.0, 0.0, 1024.0, 512.0) : level < 1.5 ? float4(0.0, 512.0, 512.0, 256.0) : float4(512.0, 512.0, 256.0, 256.0);
}

/** The shape of the whole picture; `frame()` is that of the drawing, and a map has another one. */
float2 cloudbankView() { return u[1].xy / min(u[1].x, u[1].y); }

/** The slant of the maps. A look that is steeper or flatter than its map meets a little of what a map can't hold. */
float cloudbankSlant() { return 0.7 * CLOUDBANK_LENS / ((1.0 - cloudbankEyeLine()) * cloudbankView().y); }

/** Which way map 0, 1 or 2 looks: so far to the side for each step ahead, near the middle of its third of the picture. */
float cloudbankSideways(float side) { return (side - 1.0) * 0.3 * cloudbankView().x / CLOUDBANK_LENS; }

/**
 * Round billows: 1 on a point, falling with the square of the distance to it. A
 * block of `many` cells on each side has one point in every cell and repeats.
 * The nearest point is in the place's own cell or one that touches it.
 */
float cloudbankCells(float3 p, float many, uint seed)
{
    float3 place = p * many;
    float3 first = floor(place) - 1.0;
    float height = 0.0;
    for (int floor_ = 0; floor_ < 3; floor_++)
    {
        for (int row = 0; row < 3; row++)
        {
            for (int column = 0; column < 3; column++)
            {
                float3 home = first + float3(float(column), float(row), float(floor_));
                float3 same = gmod3(home, many);
                float3 point_ = home + random3(hashCell(same.xy + same.z * 37.0, seed));
                float away = distance(place, point_);
                height = max(height, 1.0 - away * away);
            }
        }
    }
    return height;
}

float2 cloudbankBumpsAt(float3 p)
{
    return float2(0.58 * cloudbankCells(p, 4.0, 1u) + 0.28 * cloudbankCells(p, 8.0, 2u) + 0.14 * cloudbankCells(p, 16.0, 3u),
        0.6 * cloudbankCells(p, 3.0, 4u) + 0.4 * cloudbankCells(p, 6.0, 5u));
}

float4 cloudbankPassBump(float2 frag)
{
    float2 at = floor(frag);
    float2 tile = floor(at / 64.0);
    float2 across = (at - tile * 64.0 - 0.5) / 62.0;
    float3 p = float3(across.x, (tile.x + tile.y * 8.0) / 64.0, across.y);
    return float4(cloudbankBumpsAt(p), cloudbankBumpsAt(p + float3(0.0, 1.0 / 64.0, 0.0))).xzyw;
}

/** The billows, 0 in the creases and 1 on top, and in y soft lumps. They repeat every 1. */
float2 cloudbankBumps(Texture2D from, float3 p, float2 corner, float2 all)
{
    p -= floor(p);
    return cloudbankInFloors(from, float3(1.0 + 62.0 * p.xz, 64.0 * p.y), 64.0, corner, all);
}

float2 cloudbankRawBump(float3 p) { return cloudbankBumps(t0, p, (0.0).xx, (512.0).xx); }

/**
 * Two distances as one, without a crease. Closer to each other than `reach`,
 * the smaller one is lowered by `reach * (u^2 + u^3) / 10`, where `u` falls from
 * 1 at the crease to 0 at `reach`. Its slope is a half at the crease, so what
 * comes from both sides meets there in one direction, and 0 at the far end.
 */
float cloudbankJoined(float a, float b, float reach)
{
    float u = 1.0 - min(abs(b - a) / reach, 1.0);
    float lowered = 0.1 * reach * u * u * (1.0 + u);
    return min(a, b) - lowered;
}

/** Balls over balls: a column, and on each of its balls some smaller ones. */
float cloudbankTower(float3 p, float wide, float tall, uint seed, float far)
{
    for (int i = 0; i < 5; i++)
    {
        float3 a = random3(hashCell(float2(float(i), 0.0), seed)) - 0.5;
        float up = float(i) / 4.0;
        float r = wide * (1.0 - 0.45 * up) * (1.0 + 0.4 * a.z);
        float3 c = float3(0.7 * wide * a.x + 0.12 * tall * up, 0.25 * wide + tall * up, 0.7 * wide * a.y);
        float body = length(p - c) - r;
        if (body < far + r)
        {
            far = cloudbankJoined(far, body, 0.5 * r);
            for (int j = 0; j < 7; j++)
            {
                float3 b = random3(hashCell(float2(float(j), float(i + 1)), seed));
                float3 way = normalize(float3(b.x - 0.5, 0.7 * b.y - 0.15, b.z - 0.5));
                float small = r * (0.3 + 0.3 * frac(b.y * 7.0));
                far = cloudbankJoined(far, length(p - c - way * r) - small, 0.375 * small);
            }
        }
    }
    return far;
}

/** How far outside the cloud, and in y how rough it is there. */
float2 cloudbankMassAt(float3 p)
{
    float3 q = p * 0.5 + 3.7 * random3(seedOf(3u));
    float far = 9.0;
    float rough = 0.5 + 0.7 * ramp(cloudbankRawBump(q + 0.2).y, 0.45, 0.8);
    float2 cell = floor((p.xz + 1.0) * 2.5);
    for (int i = 0; i < 9; i++)
    {
        float2 near = cell + float2(float(i % 3), float(i / 3)) - 1.0;
        float2 same = gmod2(near, 5.0);
        float3 a = random3(hashCell(same, seedOf(1u)));
        float2 foot = (near + 0.15 + 0.7 * a.xy) * 0.4 - 1.0;
        far = cloudbankTower(p - float3(foot.x, 0.12, foot.y), 0.12 + 0.1 * a.z, 0.45 * a.y * a.y * a.y, hash(uint2(same) + seedOf(2u)), far);
    }
    far = cloudbankJoined(far, p.y - 0.2, 0.15);
    return float2(far - 0.12 * (cloudbankRawBump(q).x - 0.5) - 0.07 * rough * (cloudbankRawBump(q * 2.0 + 0.4).x - 0.5),
        rough * (0.4 + 0.6 * ramp(p.y, 0.15, 0.5)));
}

float4 cloudbankPassMass(float2 frag)
{
    float3 p = cloudbankPlaceOf(floor(frag));
    return float4(cloudbankMassAt(p), cloudbankMassAt(p + float3(0.0, 1.0 / (CLOUDBANK_FLOORS - 1.0), 0.0))).xzyw;
}

/** How much cloud there is that way. */
float cloudbankCrossed(float3 p, float3 way, float t, float pace)
{
    float sum = 0.0;
    [loop] for (int i = 0; i < 14; i++)
    {
        float3 q = p + way * t;
        if (q.y < 1.0)
        {
            sum += ramp(cloudbankInFloors(t0, cloudbankSpot(q), CLOUDBANK_FLOOR, (0.0).xx, CLOUDBANK_BODY).x, 0.02, -0.06) * pace
                * clamp(q.y / pace + 0.5, 0.0, 1.0);
        }
        t += pace;
        pace *= 1.13;
    }
    return sum;
}

/** The part of the sky that is seen from there. */
float cloudbankOpen(float3 p)
{
    float sum = exp(-7.0 * cloudbankCrossed(p, float3(0.0, 1.0, 0.0), 0.04, 0.03));
    for (int i = 0; i < 5; i++)
    {
        float turn = 1.2566 * float(i);
        sum += exp(-7.0 * cloudbankCrossed(p, float3(0.8 * cos(turn), 0.6, 0.8 * sin(turn)), 0.04, 0.03));
    }
    return sum / 6.0;
}

float4 cloudbankPassVolume(float2 frag)
{
    float2 at = floor(frag);
    if (at.x < CLOUDBANK_BODY.x)
    {
        return at.y < CLOUDBANK_BODY.y ? t0.SampleLevel(s0, flipUv((at + 0.5) / CLOUDBANK_BODY), 0.0) : (0.0).xxxx;
    }
    at.x -= CLOUDBANK_BODY.x;
    if (at.x >= CLOUDBANK_BODY.x)
    {
        at.x -= CLOUDBANK_BODY.x;
        return t1.SampleLevel(s0, flipUv((at + 0.5) / 512.0), 0.0);
    }
    float3 p = cloudbankPlaceOf(at);
    float3 after = p + float3(0.0, 1.0 / (CLOUDBANK_FLOORS - 1.0), 0.0);
    // The layer is kept upside down: its towers hang from the sky.
    float3 way = cloudbankSunWay() * float3(1.0, -1.0, 1.0);
    return float4(cloudbankCrossed(p, way, 0.05, 0.02), cloudbankCrossed(after, way, 0.05, 0.02), cloudbankOpen(p), cloudbankOpen(after));
}

float2 cloudbankMass(float3 p) { return cloudbankInFloors(t0, cloudbankSpot(p), CLOUDBANK_FLOOR, (0.0).xx, CLOUDBANK_VOLUME); }

float2 cloudbankBump(float3 p) { return cloudbankBumps(t0, p, float2(2.0 * CLOUDBANK_BODY.x, 0.0), CLOUDBANK_VOLUME); }

/** How much cloud the sun has to cross to a place, and how much sky it sees. */
float2 cloudbankLamp(float3 p) { return cloudbankInFloors(t0, cloudbankSpot(p), CLOUDBANK_FLOOR, float2(CLOUDBANK_BODY.x, 0.0), CLOUDBANK_VOLUME); }

/** How far outside the cloud a place is with its billows on it, how high on a
 *  billow, and in z the first without them. */
float3 cloudbankOutside(float3 p, float wide)
{
    float2 two = cloudbankMass(p);
    float far = min(two.x, p.y - 0.02);
    float high = 0.5;
    float rough = u[3].w * two.y;
    if (far < 0.16)
    {
        // The small ones rise faster.
        high = lerp(0.5, cloudbankBump(p * 2.0).x, detailFade(30.0 * wide));
        far -= 0.33 * rough * (high - 0.5) * ramp(far, 0.16, 0.0);
        if (far < 0.05 && wide < 0.006)
        {
            float fine = (cloudbankBump(p * 7.0).x - 0.5) * detailFade(60.0 * wide);
            far -= 0.12 * rough * fine * ramp(far, 0.05, 0.0);
            high += 0.4 * fine;
        }
    }
    return float3(far, high, two.x);
}

/** The first of the cloud that a slanted look from above meets, and its light. */
float4 cloudbankPassRoof(float2 frag)
{
    float2 at = floor(frag);
    float side = floor(at.x / 1024.0);
    at.x -= side * 1024.0;
    float level = at.y < 512.0 ? 0.0 : at.x < 512.0 ? 1.0 : 2.0;
    float4 leaf = cloudbankLeafOf(level);
    at -= leaf.xy;
    if (at.x >= leaf.z)
    {
        return (0.0).xxxx;
    }
    float2 across = at / (leaf.zw - 1.0) * 2.0 - 1.0;
    float wide = 0.4 * 2.0 / leaf.z;
    float3 way = float3(cloudbankSideways(side) * cloudbankSlant(), -1.0, cloudbankSlant());
    float pace = 1.0 / length(way);
    float3 p = float3(across.x, 1.0, across.y - cloudbankSlant());
    float down = 0.0;
    float before = 0.0;
    float was = 1.0;
    float3 found = (1.0).xxx;
    [loop] for (int i = 0; i < 160; i++)
    {
        found = cloudbankOutside(p + way * down, wide);
        if (found.x < 0.0) break;
        was = found.x;
        before = down;
        down += max(0.6 * found.x, 0.0015) * pace;
    }
    for (int i = 0; i < 6; i++)
    {
        float mid = 0.5 * (before + down);
        if (cloudbankOutside(p + way * mid, wide).x < 0.0) down = mid; else before = mid;
    }
    p += way * down;
    float high = p.y;
    // The light a little inside, where the eye gets it from.
    p += way * pace * 0.006;
    found = cloudbankOutside(p, wide);
    float2 sunAt = (u[4].xy - float2(0.5, cloudbankEyeLine())) * cloudbankView();
    float3 sun = normalize(float3(sunAt.x, -min(sunAt.y, 0.12), lerp(-0.6, CLOUDBANK_LENS, u[4].z)));
    float2 lit = cloudbankLamp(p);
    float near = 0.02 * ramp(cloudbankOutside(p + sun * 0.015, wide).x, 0.01, -0.02)
        + 0.03 * ramp(cloudbankOutside(p + sun * 0.045, wide).x, 0.01, -0.03);
    float deep = 120.0 * (lit.x + near);
    // What looks up and to the eye gets the light of the sky: that shapes the shade.
    float fill = clamp(0.5 + 2.2 * (cloudbankMass(p + float3(-0.09, 0.15, -0.13)).x - found.z), 0.0, 1.0);
    float crease = lerp(0.7, ramp(found.y, 0.2, 0.75), 0.25 + 0.75 * exp(-0.2 * deep));
    return float4(high, min(deep, 60.0), lerp(0.6, 1.3, fill) * lerp(0.75, 1.0, crease),
        (0.36 + 0.64 * lit.y) * lerp(0.5, 1.1, crease) * lerp(0.45, 1.45, fill));
}

float cloudbankScatter(float facing, float forward)
{
    float even = 1.0 + forward * (forward - 2.0 * facing);
    return (1.0 - forward * forward) / (even * sqrt(even));
}

/** The dull air under the cloud: light only where the sun comes in, and rain. */
float3 cloudbankAir(float3 look, float3 sun)
{
    float near = 1.0 - dot(look, sun);
    float2 side = look.xy / look.z;
    float turn = loopTurn();
    float fall = side.x + 0.35 * side.y;
    float rain = 0.5 + 0.2 * sin(11.0 * fall + 2.0 * sin(4.3 * fall + turn)) + 0.13 * sin(27.0 * fall + 3.0 * sin(7.1 * fall - turn));
    float3 light = lerp(palette(0.7, 4), palette(0.35, 4),
        exp(-7.0 * (1.0 - dot(normalize(look.xz), normalize(sun.xz)))) * clamp(1.25 - 0.7 * rain, 0.0, 1.0));
    light *= 1.0 - 0.3 * rain * exp(-9.0 * max(look.y, 0.0));
    return light + (1.0 - light) * paletteEnd(4) * (0.2 * exp(-14.0 * near) + 0.8 * exp(-70.0 * near)) * u[4].z;
}

/** From a place under the layer to the light spot that was asked for. */
float2 cloudbankFromSpot(float2 at, float far) { return at - float2((u[3].x - 0.5) * frame().x * far / CLOUDBANK_LENS, far); }

/** The map for a look. */
float cloudbankSideOf(float3 look) { return clamp(floor(1.5 + 3.0 * look.x / look.z * CLOUDBANK_LENS / cloudbankView().x), 0.0, 2.0); }

/** So far away the haze has swallowed the cloud. */
static const float CLOUDBANK_GONE = 14.0;

/** The eye under the layer; the layer is kept upside down, so it looks down on it. */
struct CloudbankWalk
{
    float3 look;
    float tall;
    float2 eye;
    /** The map for this look, and how far the look goes aside and ahead on it for each step down. */
    float side;
    float2 lean;
    /** How far the wind has carried the cloud: once over its map in a loop. */
    float wind;
    float start;
    float end;
};

CloudbankWalk cloudbankWalkOf(float2 uv)
{
    CloudbankWalk walk = (CloudbankWalk)0;
    walk.look = cloudbankLookOf(uv) * float3(1.0, -1.0, 1.0);
    walk.tall = 1.1 + 0.3 * frame().y * frame().y / u[3].z;
    walk.eye = 60.0 * random2(seedOf(7u));
    walk.side = cloudbankSideOf(walk.look);
    walk.lean = float2(cloudbankSideways(walk.side), 1.0) * cloudbankSlant();
    walk.wind = 2.0 * u[0].z / u[2].x;
    float down = min(walk.look.y, -0.003);
    walk.start = max((1.0 - walk.tall) / down, 0.05);
    walk.end = min(walk.tall / -down, CLOUDBANK_GONE);
    return walk;
}

/** A wave as `sin`, out of two parabolas: a frame needs six for each step. */
float3 cloudbankWave(float3 x)
{
    x = frac(x / TAU) - 0.5;
    return x * (16.0 * abs(x) - 8.0);
}

/** A place `t` along the walk, on the map and in y as it is. */
float3 cloudbankBodyAt(CloudbankWalk walk, float t)
{
    float3 at = float3(walk.eye.x, walk.tall, walk.eye.y) + walk.look * t;
    // The layer hangs lower here and there, and its large masses swell and shrink to the sides. Swelling up and down
    // would tilt the looks out of what the slanted map can hold.
    float3 low = cloudbankWave(float3(at.x * 0.83, at.z * 0.31 + 0.7 * at.x, at.z * 0.47 - 0.9 * at.x));
    float2 swell = 0.02 * cloudbankWave(float3(5.0 * at.y + loopTurn(), 5.0 * at.x + loopTurn() + 4.0, 0.0)).xy;
    float y = at.y + 0.05 * (low.x + low.y + low.z + 0.3);
    return float3(at.x + swell.x - walk.lean.x * (1.0 - y), y, at.z + swell.y + walk.wind + walk.lean.y * y);
}

/** A size of a look's map on the picture: its corner and its extent. */
float4 cloudbankPageOf(float level, float side)
{
    float4 leaf = cloudbankLeafOf(level);
    return float4(leaf.xy + float2(1024.0 * side, 0.0) + 0.5, leaf.zw - 1.0) / CLOUDBANK_ROOF.xyxy;
}

float4 cloudbankRoof(float3 p, float4 page)
{
    return t0.SampleLevel(s0, flipUv(page.xy + min(frac(p.xz * 0.5 + 0.5), (0.9999).xx) * page.zw), 0.0);
}

/** How fast a look can come nearer to the cloud, for each step along it. */
float cloudbankHurry(CloudbankWalk walk)
{
    return -walk.look.y + 2.0 * abs(walk.look.x + walk.lean.x * walk.look.y) + abs(walk.look.z + walk.lean.y * walk.look.y);
}

/** Steps grow with the distance, faster and faster: the haze hides what they miss. */
float cloudbankStepOut(float t) { return 0.0001 * t * t * t; }

/** How far it is clear around a pixel, as 1 / the distance. */
float4 cloudbankPassShape(float2 frag)
{
    CloudbankWalk walk = cloudbankWalkOf(frag / u[0].xy);
    float pixel = texel() / CLOUDBANK_LENS;
    float t = walk.start;
    float clear_ = t;
    float rate = 1.0 / cloudbankHurry(walk);
    float4 page = cloudbankPageOf(1.0, walk.side);
    [loop] for (int i = 0; i < 160; i++)
    {
        float3 p = cloudbankBodyAt(walk, t);
        float gap = p.y - cloudbankRoof(p, page).x - 2.0 * pixel * t;
        if (gap < 0.0 || t > walk.end) break;
        clear_ = t;
        t += max(min(0.8 * gap * rate, 0.06 * t), 0.006 + 2.0 * pixel * t + cloudbankStepOut(t));
    }
    return float4(1.0 / clear_, 0.0, 0.0, 1.0);
}

static const int CLOUDBANK_STEPS = 56;

/** The cloud's light at a place of the map, with the haze before it. */
float3 cloudbankShine(float4 kept, CloudbankWalk walk, float t, float2 glow, float wide, float3 dull)
{
    float2 at = walk.look.xz * t;
    float deep = kept.y;
    float3 way = exp(-deep * float3(1.0, 0.25, 0.06)) * float3(1.6, 0.5, 0.16) * float3(1.0, kept.z, kept.z);
    // The sun comes in by one opening, and a little by another over the head.
    float2 off = cloudbankFromSpot(at, 3.2);
    float2 high = cloudbankFromSpot(at, 0.9) + float2(0.6, 0.0);
    way *= float3(0.06, 0.06, 0.02) + exp(-dot(off * off, float2(0.5, 0.3))) + float3(0.3, 0.25, 0.06) * exp(-1.5 * dot(high, high));
    // Far away an edge is thinner than a pixel, and burns less.
    way.x *= exp(-150.0 * wide);
    float all = way.x * glow.x + way.y * glow.y + way.z;
    float3 color = paletteEnd(4) * all * 0.8 + paletteStart() * kept.w;
    return lerp(dull, color, exp(-(0.01 + 0.2 * u[4].w * u[4].w) * t * (1.2 + 0.12 * t)) * ramp(t, CLOUDBANK_GONE, 0.6 * CLOUDBANK_GONE));
}

float4 cloudbankPassLook(float2 frag)
{
    float2 uv = frag / u[0].xy;
    float3 sun = cloudbankSunWay();
    float3 ahead = cloudbankLookOf(uv);
    CloudbankWalk walk = cloudbankWalkOf(uv);
    float3 look = walk.look;
    if (look.y > -0.003)
    {
        return float4(sqrt(max(cloudbankAir(ahead, sun) * lerp(0.25, 1.0, exp(min(ahead.y, 0.0) * 26.0)), (0.0).xxx)), 1.0);
    }
    sun.y = -sun.y;
    float facing = dot(look, sun);
    // How much of the sun's light the cloud throws to the eye: at its rim, and from a little deeper.
    float2 glow = float2(0.5 * cloudbankScatter(facing, 0.8) + 0.6 * cloudbankScatter(facing, -0.15), 0.5 * cloudbankScatter(facing, 0.45) + 0.5);
    float pixel = texel() / CLOUDBANK_LENS;
    // The nearest that the rough pass found around this pixel.
    float2 e = 4.0 / u[0].xy;
    float near = max(t1.SampleLevel(s0, flipUv(uv), 0.0).x, max(max(t1.SampleLevel(s0, flipUv(uv + e), 0.0).x, t1.SampleLevel(s0, flipUv(uv - e), 0.0).x),
        max(t1.SampleLevel(s0, flipUv(uv + float2(e.x, -e.y)), 0.0).x, t1.SampleLevel(s0, flipUv(uv + float2(-e.x, e.y)), 0.0).x)));
    float t = max(walk.start, 0.99 / near);
    float3 low = cloudbankAir(normalize(float3(look.x, 0.004, look.z)), sun);
    float3 dull = lerp(palette(0.7, 4), -log(1.0 - min(low, (0.97).xxx)) / 1.35, ramp(look.y, -0.24, 0.0));
    float rate = 1.0 / cloudbankHurry(walk);
    // One loop with one read in each turn, whether a look still walks or is on its way back to the face it has
    // crossed: neighbours on a chip wait for each other.
    float before = t;
    float was = 1.0;
    float gap = 1.0;
    int tries = 0;
    float4 kept = (0.0).xxxx;
    for (int i = 0; i < CLOUDBANK_STEPS && t <= walk.end; i++)
    {
        float wide = pixel * t;
        float here = tries == 0 ? t : lerp(before, t, tries > 2 ? 0.5 : clamp(was / (was - gap), 0.05, 0.95));
        float3 p = cloudbankBodyAt(walk, here);
        float4 there = cloudbankRoof(p, cloudbankPageOf(floor(ramp(wide, 0.0012, 0.0045) * 2.0 + 0.5), walk.side));
        float far = p.y - there.x;
        if (far < 0.0)
        {
            kept = there;
            t = here;
            gap = far;
            tries = max(tries, 1);
        }
        else
        {
            before = here;
            was = far;
            if (tries == 0) t += max(min(0.8 * far * rate, 0.04 * t), 0.0016 + 1.5 * wide * (1.0 + 0.1 * float(i)) + cloudbankStepOut(t));
        }
        if (tries > 0)
        {
            tries++;
            if (tries > 7 || t - before <= 0.4 * wide) break;
        }
    }
    // Beyond the end of the walk there is only haze.
    float3 light = 1.0 - exp(-1.35 * (t <= walk.end ? cloudbankShine(kept, walk, t, glow, pixel * t, dull) : dull));
    return float4(sqrt(max(light, (0.0).xxx)), 1.0);
}

/** A step in brightness from which on an edge is smoothed in full. */
static const float CLOUDBANK_EDGE = 0.10;

/** The last step: along an edge its stairs are smoothed, all else stays as it was drawn. */
float4 cloudbankPassMain(float2 frag)
{
    float2 uv = frag / u[0].xy;
    float2 e = 1.0 / u[0].xy;
    float3 color = t0.SampleLevel(s0, flipUv(uv), 0.0).rgb;
    float3 a = t0.SampleLevel(s0, flipUv(uv + e * float2(-0.5, -0.5)), 0.0).rgb;
    float3 b = t0.SampleLevel(s0, flipUv(uv + e * float2(0.5, -0.5)), 0.0).rgb;
    float3 c = t0.SampleLevel(s0, flipUv(uv + e * float2(-0.5, 0.5)), 0.0).rgb;
    float3 d = t0.SampleLevel(s0, flipUv(uv + e * float2(0.5, 0.5)), 0.0).rgb;
    // Green is close enough to how bright it looks.
    float2 rise = float2(b.g + d.g - a.g - c.g, c.g + d.g - a.g - b.g);
    float steep = max(abs(rise.x), abs(rise.y));
    if (steep > 0.3 * CLOUDBANK_EDGE)
    {
        float2 way = e * float2(-rise.y, rise.x) / steep;
        float3 along = 0.25 * (t0.SampleLevel(s0, flipUv(uv + 0.6 * way), 0.0).rgb + t0.SampleLevel(s0, flipUv(uv - 0.6 * way), 0.0).rgb
            + t0.SampleLevel(s0, flipUv(uv + 1.7 * way), 0.0).rgb + t0.SampleLevel(s0, flipUv(uv - 1.7 * way), 0.0).rgb);
        color = lerp(color, along, ramp(steep, 0.3 * CLOUDBANK_EDGE, CLOUDBANK_EDGE));
    }
    return present(color * color, frag);
}

float4 CloudbankBumpPs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassBump(gl(input.position));
}

float4 CloudbankMassPs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassMass(gl(input.position));
}

float4 CloudbankVolumePs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassVolume(gl(input.position));
}

float4 CloudbankRoofPs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassRoof(gl(input.position));
}

float4 CloudbankShapePs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassShape(gl(input.position));
}

float4 CloudbankLookPs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassLook(gl(input.position));
}

float4 CloudbankPs(LiveVsOutput input) : SV_Target
{
    return cloudbankPassMain(gl(input.position));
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
