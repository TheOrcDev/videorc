
// The looped designs (`glsl/field_kit.glsl` and the four files that use it),
// after `d3d11.hlsl` in one source, with its porting rules. Same names and
// order as the GLSL; the palette's number of stops is an argument here.

static const float TAU = 6.2831853;
/** One pixel of a 1080-line picture, in short sides. */
static const float PX = 1.0 / 1080.0;

float shortSide() { return min(u[0].x, u[0].y); }
/** One render pixel, in short sides. */
float texel() { return 1.0 / shortSide(); }
/** The picture in short sides: (1.78, 1) at 16:9. */
float2 frame() { return u[0].xy / shortSide(); }
/** The loop's angle: one turn per loop. */
float loopTurn() { return TAU * u[0].z / u[2].x; }

/** Smooth from 0 at `start` to 1 at `stop`, which may be the smaller one. */
float ramp(float value, float start, float stop)
{
    float at = clamp((value - start) / (stop - start), 0.0, 1.0);
    return at * at * (3.0 - 2.0 * at);
}

/** 0 where a signed distance is negative, 1 where positive, one pixel wide. */
float edge(float away, float print)
{
    return clamp(away / print + 0.5, 0.0, 1.0);
}

/** A line around distance 0; thinner than a pixel, it fades. */
float stripe(float away, float width, float print)
{
    float drawn = max(width, print);
    return edge(drawn * 0.5 - abs(away), print) * min(width / drawn, 1.0);
}

/** 1 while a detail of size 1 can be seen, 0 when a pixel swallows it. */
float detailFade(float print) { return ramp(print, 0.75, 0.35); }

/** The last mixing of a hash. */
uint stirred(uint h)
{
    h = (h ^ (h >> 15)) * 0x1754dc91u;
    h = (h ^ (h >> 13)) * 0x1411e4b3u;
    return h ^ (h >> 16);
}

uint halvesSwapped(uint h) { return (h << 16) | (h >> 16); }

/** 32 random bits for a pair of whole numbers. */
uint hash(uint2 p)
{
    return stirred((p.x * 0xdf8b268fu) ^ (halvesSwapped(p.y) * 0xd00ddf43u));
}

uint hashCell(float2 cell, uint seed)
{
    return hash(uint2(int2(cell)) + uint2(seed, halvesSwapped(seed)));
}

/** The look's seed for one purpose. */
uint seedOf(uint channel) { return hash(uint2(uint(u[2].y), channel)); }

float random1(uint bits) { return float(bits >> 8) / 16777216.0; }
float2 random2(uint bits) { return float2(uint2(bits & 65535u, bits >> 16)) / 65536.0; }
float3 random3(uint bits)
{
    return float3(uint3(bits, bits >> 10, bits >> 20) & 1023u) / 1024.0;
}

/** A cell corner's slope: a random one that turns, half of them each way. */
float2 cornerSlope(uint bits, float2 spin)
{
    float across = (bits & 1u) == 0u ? spin.y : -spin.y;
    float2 lean = random2(bits) * 2.0 - 1.0;
    return lean * spin.x + float2(lean.y, -lean.x) * across;
}

/** The slopes at a cell's four corners: a and b below, c and d above. */
struct Corners
{
    float2 a;
    float2 b;
    float2 c;
    float2 d;
};

/** Each corner's bits are its `hashCell`, with the work the four share done once. */
Corners cornersOf(float2 cell, uint seed, float2 spin)
{
    uint2 at = uint2(int2(cell)) + uint2(seed, halvesSwapped(seed));
    uint left = at.x * 0xdf8b268fu;
    uint right = left + 0xdf8b268fu;
    uint low = halvesSwapped(at.y) * 0xd00ddf43u;
    uint high = halvesSwapped(at.y + 1u) * 0xd00ddf43u;
    Corners corners = (Corners)0;
    corners.a = cornerSlope(stirred(left ^ low), spin);
    corners.b = cornerSlope(stirred(right ^ low), spin);
    corners.c = cornerSlope(stirred(left ^ high), spin);
    corners.d = cornerSlope(stirred(right ^ high), spin);
    return corners;
}

/** Gradient noise, mostly within 0.5 of 0. `spin` is (cos, sin) of a turn. */
float noise1(float2 p, uint seed, float2 spin)
{
    float2 cell = floor(p);
    float2 f = p - cell;
    float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    Corners corners = cornersOf(cell, seed, spin);
    float a = dot(corners.a, f);
    float b = dot(corners.b, f - float2(1.0, 0.0));
    float c = dot(corners.c, f - float2(0.0, 1.0));
    float d = dot(corners.d, f - float2(1.0, 1.0));
    return lerp(lerp(a, b, w.x), lerp(c, d, w.x), w.y);
}

/** One noise in x and its exact slope in yz. */
float3 noiseSlope(float2 p, uint seed, float2 spin)
{
    float2 cell = floor(p);
    float2 f = p - cell;
    float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    float2 dw = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    Corners corners = cornersOf(cell, seed, spin);
    float2 a = corners.a;
    float2 b = corners.b;
    float2 c = corners.c;
    float2 d = corners.d;
    float va = dot(a, f);
    float vb = dot(b, f - float2(1.0, 0.0));
    float vc = dot(c, f - float2(0.0, 1.0));
    float vd = dot(d, f - float2(1.0, 1.0));
    float twist = va - vb - vc + vd;
    float2 slope = a + w.x * (b - a) + w.y * (c - a) + w.x * w.y * (a - b - c + d)
        + dw * (w.yx * twist + float2(vb, vc) - va);
    return float3(va + w.x * (vb - va) + w.y * (vc - va) + w.x * w.y * twist, slope);
}

/** OKLab (Bjorn Ottosson, https://bottosson.github.io/posts/oklab/) to linear light. */
float3 fromOklab(float3 lab)
{
    float3 cones = float3(
        lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
        lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
        lab.x - 0.0894841775 * lab.y - 1.291485548 * lab.z);
    cones = cones * cones * cones;
    return max(float3(
        4.0767416621 * cones.x - 3.3077115913 * cones.y + 0.2309699292 * cones.z,
        -1.2684380046 * cones.x + 2.6097574011 * cones.y - 0.3413193965 * cones.z,
        -0.0041960863 * cones.x - 0.7034186147 * cones.y + 1.707614701 * cones.z), (0.0).xxx);
}

/** The look's palette at 0 to 1, in linear light. */
float3 palette(float at, int stops)
{
    float4 last = u[10];
    float3 lab = last.xyz;
    for (int i = 1; i < stops; i++)
    {
        float4 next = u[10 + i];
        lab = lerp(lab, next.xyz, clamp((at - last.w) / max(next.w - last.w, 1e-4), 0.0, 1.0));
        last = next;
    }
    return fromOklab(lab);
}

/** The palette at 0 and at 1, without the search. */
float3 paletteStart() { return fromOklab(u[10].xyz); }
float3 paletteEnd(int stops) { return fromOklab(u[9 + stops].xyz); }

/** A soft grain that stands still, as large at any size. `p` in short sides. */
float3 fineGrain(float3 light, float2 p, float amount, uint seed)
{
    float fade = detailFade(0.5 * texel() / PX);
    if (fade <= 0.0) return light;
    float2 g = p / PX + 4096.0;
    float2 still = float2(1.0, 0.0);
    float grain = noise1(float2(0.8 * g.x - 0.6 * g.y, 0.6 * g.x + 0.8 * g.y) * 0.61, seed, still)
        + 0.7 * noise1(float2(0.6 * g.x - 0.8 * g.y, 0.8 * g.x + 0.6 * g.y) * 0.29, seed + 1u, still);
    float3 seen = max(pow(max(light, (0.0).xxx), (1.0 / 3.0).xxx)
        + 0.11 * amount * grain * fade, (0.0).xxx);
    return seen * seen * seen;
}

/** Linear light to sRGB, with a dither that stands still, then Dim. */
float4 present(float3 light, float2 frag)
{
    light = max(light, (0.0).xxx);
    light /= max(1.0, max(light.r, max(light.g, light.b)));
    float3 shown = lerp(light * 12.92, 1.055 * pow(light, (1.0 / 2.4).xxx) - 0.055, step((0.0031308).xxx, light));
    uint2 p = uint2(frag);
    shown += (random1(hash(p)) - random1(hash(p + 8191u))) / 255.0;
    return float4(clamp(shown, 0.0, 1.0) * (1.0 - u[1].z), 1.0);
}

// ---------------------------------------------------------------- Horizon
// Horizon: a thin line of light on the edge of a dark planet.
//
// - `u[3] = (curve, height, light, glow)`.
// - `u[4] = (edge width in short sides, haze, 1 with the sky above the edge or
//   -1 below it, 0)`.
// - Palette: the first colour is the ground, the last one the edge itself.

/** The palette without the corner each stop makes: in a wide gradient they show as lines. */
float3 tint(float air)
{
    float at = 1.0 - exp(-air);
    return 0.25 * (palette(at - 0.09, 6) + palette(at + 0.09, 6)) + 0.5 * palette(at, 6);
}

/** How bright the stars are, 0 to 1 and more. Finer than a pixel, a star spreads over it. */
float stars(float2 p, float amount, uint seed, float turn, float print)
{
    float3 light = (0.0).xxx;
    for (int i = 0; i < 3; i++)
    {
        float size = 5.0 * exp2(1.35 * float(i));
        float cellPrint = print * size;
        float2 at = p * size;
        float2 corner = floor(at - 0.5);
        for (int j = 0; j < 4; j++)
        {
            float2 cell = corner + float2(float(j & 1), float(j >> 1));
            uint bits = hashCell(cell, seed + uint(i) * 131u);
            float3 dice = random3(bits);
            float seen = ramp(amount * 1.05, dice.x, dice.x + 0.02);
            // Most cells hold no star.
            if (seen <= 0.0) continue;
            uint more = hash(uint2(bits, 5u));
            float3 other = random3(more);
            float2 off = at - cell - random2(hash(uint2(more, 3u)));
            float rare = dice.y * dice.y;
            rare *= rare;
            float bright = 0.02 + rare * rare;
            float wide = (0.0045 + 0.0105 * sqrt(bright)) * exp2(0.7 * float(i));
            float drawn = max(wide, 0.75 * cellPrint);
            float spot = exp(-dot(off, off) / (drawn * drawn)) * wide * wide / (drawn * drawn);
            float twinkle = 1.0 + 0.35 * sin(turn * (1.0 + floor(3.0 * other.y)) + TAU * other.x);
            float3 heat = lerp(
                lerp(float3(1.0, 0.62, 0.36), float3(1.0, 0.95, 0.9), min(2.0 * other.z, 1.0)),
                float3(0.62, 0.76, 1.0),
                max(2.0 * other.z - 1.0, 0.0));
            light += heat * spot * bright * twinkle * seen;
        }
    }
    return 10.0 * dot(light, float3(0.2126, 0.7152, 0.0722));
}

float4 HorizonPs(LiveVsOutput input) : SV_Target
{
    float2 frag = gl(input.position);
    float turn = loopTurn();
    float2 spin = float2(cos(turn), sin(turn));
    float print = texel();
    float2 view = frame();
    float curve = u[3].x;
    float glow = u[3].w;
    float haze = u[4].y;
    float2 p = (frag / u[0].xy - 0.5) * view * u[4].z;

    // From the top of the edge, written so that it also holds with no curve.
    float bend = 2.2 * curve * curve / min(view.x, 1.4);
    float2 q = p - float2(0.0, (u[3].y - 0.5) * view.y);
    float lift = 2.0 * q.y + bend * dot(q, q);
    float away = lift / (1.0 + sqrt(max(1.0 + bend * lift, 0.0)));
    float along = bend > 0.001 ? atan2(bend * q.x, 1.0 + bend * q.y) / bend : q.x;
    float off = along - ((u[3].z - 0.5) * view.x + 0.05 * sin(turn));

    // Air thins out quickly with height. Its light reaches along the edge and glares around the sun.
    float past = max(away, 0.0);
    float deep = max(-away, 0.0);
    float tall = 0.012 + 0.1 * glow;
    float close = 1.0 / (1.0 + lerp(4.0, 16.0, curve) * off * off);
    float reach = pow(close, 0.8);
    float glare = 1.0 / (1.0 + 40.0 * off * off + 160.0 * away * away / (0.25 + glow));

    float3 light = float3(0.0, 0.0, 0.0);
    float solid = edge(away, print);
    if (solid > 0.0)
    {
        // Dust lies in thin layers.
        float layer = noise1(float2(off * 2.5, 5.0 * log(1.0 + 6.0 * past / tall)), seedOf(1u), spin);
        float band = past / tall - 2.4 - layer;
        float veil = exp(-past / tall * (1.0 + 1.4 * haze * layer)) + 0.3 * haze * exp(-band * band * 9.0);
        float air = 1.1 * reach * veil + 1.3 * glow * glare * sqrt(glare)
            + 0.16 * glow / (1.0 + 7.0 * (off * off + away * away));
        light = tint(1.6 * air);
        // The light of the air drowns the stars near the edge.
        float dark = exp(-9.0 * air);
        if (dark > 0.002)
        {
            light = lerp(light, paletteEnd(6), clamp(0.6 * dark * stars(p, 0.2, seedOf(2u), turn, print), 0.0, 1.0));
        }
    }
    if (solid < 1.0)
    {
        // The ground is dark, but the clouds next to the edge catch some of that light.
        float2 at = float2(off * 5.0, 34.0 * sqrt(deep + 0.0004));
        uint seed = seedOf(3u);
        float cloud = 0.0;
        float total = 0.0;
        float weight = 1.0;
        float scale = 1.0;
        for (int i = 0; i < 5; i++)
        {
            float seen = detailFade(30.0 * print * scale);
            total += weight;
            if (seen > 0.0) cloud += noise1(at * scale, seed + uint(i) * 7919u, spin) * weight * seen;
            weight *= 0.55;
            scale *= 2.0;
        }
        float lit = reach * (0.5 + 0.9 * cloud / total) * exp(-deep / (0.02 + 0.05 * glow))
            + 0.55 * glow * glare * glare;
        lit = max(lit, 0.0);
        float3 ground = lerp(paletteStart() * 0.4, tint(1.1 * lit), 1.0 - exp(-8.0 * lit));
        light = solid > 0.0 ? lerp(ground, light, solid) : ground;
    }

    float drawn = stripe(away, u[4].x * (0.15 + 1.4 * close), print);
    return present(lerp(light, paletteEnd(6), drawn * ramp(close, -0.05, 0.75)), frag);
}

// ---------------------------------------------------------------- Smoke
// Smoke: a few thin sheets of smoke that rise, open and curl, or lie on the
// ground.
//
// - `u[2].z`: 0 a thread that rises, 1 fog on the ground.
// - `u[3] = (amount, sheets, curl, rise)`, `u[4].x`: softness.

/** A noise's slope, and how the slope itself changes: along x, along y, across. */
struct Bend
{
    float2 slope;
    float3 change;
};

Bend noiseBend(float2 p, uint seed, float2 spin)
{
    float2 cell = floor(p);
    float2 f = p - cell;
    float2 w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    float2 dw = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    float2 ddw = 60.0 * f * (f * (2.0 * f - 3.0) + 1.0);
    Corners corners = cornersOf(cell, seed, spin);
    float2 a = corners.a;
    float2 b = corners.b;
    float2 c = corners.c;
    float2 d = corners.d;
    float va = dot(a, f);
    float vb = dot(b, f - float2(1.0, 0.0));
    float vc = dot(c, f - float2(0.0, 1.0));
    float vd = dot(d, f - float2(1.0, 1.0));
    float twist = va - vb - vc + vd;
    float2 lean = a - b - c + d;
    float2 rest = w.yx * twist + float2(vb, vc) - va;
    float2 alongX = b - a + w.y * lean;
    float2 alongY = c - a + w.x * lean;
    Bend bend = (Bend)0;
    bend.slope = a + w.x * (b - a) + w.y * alongY + dw * rest;
    bend.change = float3(
        2.0 * dw * float2(alongX.x, alongY.y) + ddw * rest,
        dw.y * alongY.x + dw.x * alongX.y + dw.x * dw.y * twist);
    return bend;
}

/** Where the whirls take the point `from`, and a step to the right and up from it. */
struct Stirred
{
    float2 from;
    float2 to;
    float2 right;
    float2 above;
};

/** Moves `p` as whirls stir a liquid. Two whirls of each size, then half as large. */
Stirred stir(float2 p, float amount, int steps, uint seed, float2 spin)
{
    Stirred whirls = (Stirred)0;
    whirls.from = p;
    whirls.right = float2(1.0, 0.0);
    whirls.above = float2(0.0, 1.0);
    for (int i = 0; i < steps; i++)
    {
        float size = float(1 << (i / 2));
        Bend bend = noiseBend(p * size, seed + uint(i) * 7919u, spin);
        p += float2(bend.slope.y, -bend.slope.x) * amount / size;
        whirls.right += amount * float2(dot(bend.change.zy, whirls.right), -dot(bend.change.xz, whirls.right));
        whirls.above += amount * float2(dot(bend.change.zy, whirls.above), -dot(bend.change.xz, whirls.above));
    }
    whirls.to = p;
    return whirls;
}

float heightOf(float2 q)
{
    return max(u[2].z < 0.5 ? q.x : q.y, 0.0) / u[3].w;
}

float widthOf(float up, float3 b)
{
    return u[2].z < 0.5
        ? 0.007 + 0.08 * up + 0.42 * up * up * (0.6 + 0.8 * b.x)
        : 0.3 * u[3].w * (0.6 + 0.6 * b.x);
}

/** Where a point enters the whirls. A thread wavers on its way up. */
float2 beforeWhirls(float2 q, int i, float3 way, float turn)
{
    if (u[2].z < 0.5)
    {
        q.y += u[3].z * (0.015 + 0.2 * heightOf(q))
            * (sin(4.1 * q.x + 6.28 * way.x - turn) + 0.5 * sin(7.3 * q.x + 6.28 * way.y - 2.0 * turn));
        return q * 1.2;
    }
    return q * float2(0.7, 1.3) + 3.0 * float(i);
}

/** Where a point falls along sheet `i` and across it. `whirls` were read at it or right beside it. */
float2 place(float2 q, int i, float3 a, float3 b, float3 way, float turn, Stirred whirls)
{
    float up = heightOf(q);
    float wide = widthOf(up, b);
    float2 before = beforeWhirls(q, i, way, turn);
    float2 off = before - whirls.from;
    float2 after = whirls.to + off.x * whirls.right + off.y * whirls.above;
    if (u[2].z < 0.5)
    {
        // One thread that goes up, wavers and then opens.
        q = lerp(before, after, ramp(up, 0.1, 0.8)) / 1.2;
        q.y += (a.y - 0.5) * 0.8 * up * up;
    }
    else
    {
        // Sheets that lie one over another, as far as the picture goes.
        q = (after - 3.0 * float(i)) / float2(0.7, 1.3);
        q.y -= u[3].w * (0.06 + 0.13 * float(i)) + 0.08 * sin(1.3 * q.x + 6.28 * a.y + turn);
    }
    return float2(q.x, q.y / wide);
}

/**
 * A thin sheet folded in depth and seen on edge: in x how much of it falls on
 * the pixel, in y from which part of it, -1 to 1. The sheet is a chain of
 * parabolas, and each one gives exactly where it crosses the pixel, so a fold
 * is sharp at any size and has no noise.
 */
float2 foldedSheet(float2 at, float2 scale, float4 tall, float4 along, float4 across, float4 phase, float blur, float pixel, float3 fibers)
{
    // Rising smoke is one sheet or a few and shows its threads; fog is many, and soft.
    int nodes = u[2].z < 0.5 ? 28 : 14;
    float ds = 2.0 / float(nodes - 1);
    phase += along * at.x - across;
    float4 rise = sin(phase);
    float4 run = cos(phase);
    float4 stepRise = sin(across * ds);
    float4 stepRun = cos(across * ds);
    float soft = max(1.2 * pixel, blur / scale.y);
    // The widest a pixel can be on this sheet.
    float widest = length(float2(scale.y, dot(tall, abs(along)) * scale.x)) * soft;
    float s = -1.0;
    float q0 = 0.0;
    float q1 = 0.0;
    float sum = 0.0;
    float from = 0.0;
    [loop] for (int j = 0; j < nodes; j++)
    {
        float q2 = s + dot(tall, rise) - at.y;
        if (j > 1)
        {
            // From one middle to the next, with the node as handle: lo + 2 B t + A t^2.
            float lo = 0.5 * (q0 + q1);
            float hi = 0.5 * (q1 + q2);
            // The piece stays between its two ends and its handle: most don't touch the pixel.
            bool touches = min(min(lo, hi), q1) < widest && max(max(lo, hi), q1) > -widest;
            if (touches)
            {
                float A = lo - 2.0 * q1 + hi;
                float B = q1 - lo;
                if (abs(A) < 1e-4)
                {
                    B -= 0.5 * (1e-4 - A);
                    A = 1e-4;
                }
                float lean = dot(tall * along, run) * scale.x;
                float w = length(float2(scale.y, lean)) * soft;
                // Where both ways of the parabola enter the pixel and leave it; four
                // widths make a soft pixel.
                float4 reach = w * float4(0.25, 0.5, 0.75, 1.0);
                float4 above = B * B - A * (lo + reach);
                float4 under = sqrt(max(above + 2.0 * A * reach, (0.0).xxxx));
                above = sqrt(max(above, (0.0).xxxx));
                float4 t0 = clamp((above - B) / A, 0.0, 1.0);
                float4 t1 = clamp((under - B) / A, 0.0, 1.0);
                float4 t2 = clamp((-above - B) / A, 0.0, 1.0);
                float4 t3 = clamp((-under - B) / A, 0.0, 1.0);
                float2 part = float2(dot(abs(t0 - t1), (1.0).xxxx), dot(abs(t2 - t3), (1.0).xxxx)) * 0.2 * ds / w;
                if (part.x + part.y > 0.0)
                {
                    float2 much = abs(float2(t0.w - t1.w, t2.w - t3.w)) * ds;
                    float2 where = s + (0.5 * float2(t0.w + t1.w, t2.w + t3.w) - 1.5) * ds;
                    float2 inside = 1.0 - where * where;
                    part *= inside * inside;
                    // Threads that fold with it. They fade when the pixel holds more than one.
                    float fine = 19.0;
                    for (int k = 0; k < 3; k++)
                    {
                        part *= 1.0 + 0.3 * cos(where * fine + fibers[k]) * exp(-0.02 * much * much * fine * fine);
                        fine *= 2.4622888;
                    }
                    sum += part.x + part.y;
                    from += dot(part, where);
                }
            }
        }
        q0 = q1;
        q1 = q2;
        s += ds;
        float4 last = rise;
        rise = rise * stepRun + run * stepRise;
        run = run * stepRun - last * stepRise;
    }
    return float2(sum, from / max(sum, 1e-4));
}

/** Sheet `i`: how much of it falls on the pixel, and from which part. */
float2 sheet(float2 q, int i, float turn, float2 spin)
{
    bool rising = u[2].z < 0.5;
    uint bits = hashCell(float2(float(i), 0.0), seedOf(1u));
    float3 a = random3(bits);
    float3 b = random3(hash(uint2(bits, 3u)));
    float3 way = random3(seedOf(2u));
    uint whirl = seedOf(3u);
    Stirred whirls = stir(beforeWhirls(q, i, way, turn), (rising ? 0.36 : 0.7) * u[3].z, rising ? 3 : 4, whirl, spin);
    float2 at = place(q, i, a, b, way, turn, whirls);
    float up = heightOf(q);
    float wide = widthOf(up, b);
    float there = rising
        ? ramp(at.x, -0.03, 0.05) * ramp(up, 1.3, 0.3)
        : exp(-2.2 * up * up) * (0.6 + 0.5 * a.z);
    float open = rising ? ramp(up, 0.0, 0.6) : 1.0;
    if (there <= 0.0) return (0.0).xx;
    float4 along = (rising ? float4(2.6, -3.9, 5.6, 8.3) : float4(1.1, -1.7, 2.9, 4.7))
        * (0.8 + 0.4 * float4(b, a.z));
    float4 across = float4(2.2, 4.1, 6.3, 9.9) * (0.85 + 0.3 * float4(a, b.x));
    float4 tall = float4(0.95, 0.5, 0.28, 0.12) * 1.2 * u[3].z * open;
    // Past its folds the sheet can't fall on the pixel.
    if (abs(at.y) > 1.2 + dot(tall, (1.0).xxxx) + 0.4 / wide) return (0.0).xx;
    float4 phase = TAU * float4(a.yz, b.xy) + turn * float4(-1.0, 1.0, -2.0, -2.0);
    // The whirls stretch it, here more and there less. Asked of each point:
    // `dFdx` holds for four pixels, and a narrow fold came out as dashes.
    float print = texel();
    float2 aside = place(q + float2(print, 0.0), i, a, b, way, turn, whirls) - at;
    float2 above = place(q + float2(0.0, print), i, a, b, way, turn, whirls) - at;
    float2 scale = sqrt(aside * aside + above * above) / print;
    // Where they fold the air over itself a sheet would have no width at all.
    scale = float2(clamp(scale.x, 0.5, 2.0), max(scale.y, (rising ? 0.6 : 1.2) / wide));
    float softness = u[4].x;
    float blur = (0.003 + 0.07 * softness * softness) * (1.0 + 2.0 * up) * min(scale.y, 1.5 / wide);
    float2 seen = foldedSheet(at, scale, tall, along, across, phase, blur, print, TAU * b + turn);
    return float2(seen.x * there, seen.y);
}

float4 SmokePs(LiveVsOutput input) : SV_Target
{
    float2 frag = gl(input.position);
    float turn = loopTurn();
    float2 spin = float2(cos(turn), sin(turn));
    float2 view = frame();
    float2 p = (frag / u[0].xy - 0.5) * view;
    // `q.x` goes along the smoke's way, from 0 where it is born.
    float2 q = u[2].z < 0.5
        ? float2(p.y + 0.5 * view.y, 0.2 * view.x - p.x)
        : float2(p.x, p.y + 0.5 * view.y);
    float amount = u[3].x;
    float3 light = paletteStart();
    [loop] for (int i = int(u[3].y) - 1; i >= 0; i--)
    {
        float2 seen = sheet(q, i, turn, spin);
        float cover = 1.0 - exp(-1.3 * amount * amount * seen.x);
        if (cover <= 0.0) continue;
        light = lerp(light, palette(clamp(0.38 + 0.6 * cover + 0.12 * seen.y, 0.1, 1.0), 4), cover);
    }
    return present(fineGrain(light, p, 0.08, seedOf(9u)), frag);
}

// ---------------------------------------------------------------- Topography
// Topography: the contour lines of slow hills.
//
// - `u[2].z`: 0 lines on shaded ground, 1 the guides glow.
// - `u[3] = (summit x, y from the lower left corner 0 to 1, terrain size in
//   short sides, contours)`.
// - `u[4] = (a guide every, line width in short sides, relief, 0)`.

/** Height of the land in curves, and its slope for each short side. */
float3 landAt(float2 p, float2 summit, float2 spin)
{
    float size = u[3].z;
    float2 q = p / size;
    float2 from = p - summit;
    float3 broad = noiseSlope(q + 3.0, seedOf(1u), spin);
    // Each size is turned: all in one grid, the curves would run along it.
    float3 fold = noiseSlope(float2(0.8 * q.x - 0.6 * q.y, 0.6 * q.x + 0.8 * q.y) * 1.9 + 7.0, seedOf(2u), spin);
    float3 fine = noiseSlope(float2(0.8 * q.x + 0.6 * q.y, -0.6 * q.x + 0.8 * q.y) * 4.3 + 1.0, seedOf(3u), spin);
    fold.yz = float2(0.8 * fold.y + 0.6 * fold.z, -0.6 * fold.y + 0.8 * fold.z);
    fine.yz = float2(0.8 * fine.y - 0.6 * fine.z, 0.6 * fine.y + 0.8 * fine.z);
    // Valleys as if water had cut them: there the curves make a V.
    float valley = sqrt(fold.x * fold.x + 0.012);
    float3 land = float3(
        0.62 * broad.x + 0.62 * valley + 0.05 * fine.x,
        (0.62 * broad.yz + 1.18 * fold.yz * fold.x / valley + 0.215 * fine.yz) / size);
    // One mountain. Away from it the land gets flat, and its curves few.
    float close = exp(-dot(from, from) / 0.3);
    float wild = 0.3 + 0.7 * close;
    land = land * wild + float3(0.05 + 0.62 * close, -(0.7 * land.x + 0.62) * close * from / 0.15);
    return land * u[3].w;
}

/**
 * Signed distance to the curve where a field is 0, from its value there and
 * how steep it is. `bend` keeps tops and saddles from turning into stains.
 */
float curveAt(float value, float steep, float bend)
{
    return 2.0 * value / max(steep + sqrt(steep * steep + 2.0 * abs(value) * bend), 1e-6);
}

float4 TopographyPs(LiveVsOutput input) : SV_Target
{
    float2 frag = gl(input.position);
    float turn = loopTurn();
    float2 spin = float2(cos(turn), sin(turn));
    float print = texel();
    float2 view = frame();
    float2 p = (frag / u[0].xy - 0.5) * view;
    float2 summit = (u[3].xy - 0.5) * view;
    float2 from = p - summit;
    float size = u[3].z;
    float contours = u[3].w;
    float every = max(u[4].x, 1.0);
    float width = u[4].y;
    float relief = u[4].z;
    float3 land = landAt(p, summit, spin);
    // How fast the slope turns: how far from a curve its distance can be trusted.
    float steep = length(land.yz);
    float bend = 12.0 * contours / (size * size);
    float high = clamp(land.x / contours, 0.0, 1.0);
    float calm = 0.35 + 0.65 * exp(-1.2 * dot(from, from));
    float own = floor(land.x + 0.5);
    float away = curveAt(land.x - own, steep, bend);
    // Where there is no room for all of them, the thin ones leave.
    float room = ramp(steep * PX, 0.5, 0.22);
    float3 light = float3(0.0, 0.0, 0.0);
    if (u[2].z < 0.5)
    {
        bool guide = u[4].x > 0.5 && own - every * floor(own / every) < 0.5;
        float cover = guide ? stripe(away, 1.9 * width, print) : 0.6 * stripe(away, width, print) * room;
        // Shaded as if the sun came from the upper left.
        float slope = dot(land.yz, float2(-0.64, 0.77)) * size / contours;
        float3 ground = palette(0.85 * high, 4) * (1.0 - relief * clamp(-0.17 * slope, -0.3, 0.4));
        light = lerp(ground, paletteEnd(4), cover * calm);
    }
    else
    {
        // The guides are tubes of light; the rest of the curves are barely there.
        float low = floor(land.x / every);
        float3 inkBelow = palette(0.3 + 0.7 * clamp(low * every / contours, 0.0, 1.0), 4);
        float3 inkAbove = palette(0.3 + 0.7 * clamp((low + 1.0) * every / contours, 0.0, 1.0), 4);
        light = paletteStart() + lerp(inkBelow, inkAbove, land.x / every - low) * 0.16 * calm * stripe(away, 0.8 * width, print) * room;
        float wide = width / PX * 6.0;
        for (int i = 0; i < 2; i++)
        {
            float guide = (low + float(i)) * every;
            float gap = curveAt(land.x - guide, steep, bend);
            float far = gap / PX;
            float3 ink = i == 0 ? inkBelow : inkAbove;
            // The light on the wall ends before the next tube, so no crease shows between two.
            float part = 1.0 - abs(land.x - guide) / every;
            float haze = part * part * (3.0 - 2.0 * part)
                * (0.5 / (1.0 + far * far / (wide * wide)) + 0.1 / (1.0 + far * far / (wide * wide * 25.0)));
            light += ink * haze * relief * calm * calm;
            light = lerp(light, lerp(ink, (1.0).xxx, 0.55 * relief), stripe(gap, 1.8 * width, print) * calm);
        }
    }
    return present(light, frag);
}

// ---------------------------------------------------------------- Dot Field
// Dot Field: a cloth of fine dots or dashes that a slow wave lifts. The cloth
// is seen a little from the front, so what rises moves up in the picture.
//
// - `u[2].z`: the wave, 0 long crests, 1 round hills, 2 rings.
// - `u[2].w`: the mark, 0 a dot, 1 a dash.
// - `u[3] = (focus x, y from the lower left corner 0 to 1, spacing in short
//   sides, mark size)`.
// - `u[4] = (wave height, wave scale, 0, 0)`.

struct Cloth
{
    float2 focus;
    float2 spin;
    float turn;
    float k;
    uint first;
    uint second;
};

/** The slow noises under the wave, read at `at` (from the focus). */
struct Drift
{
    float2 at;
    float3 first;
    float3 second;
};

Drift driftAt(float2 p, Cloth cloth)
{
    Drift drift = (Drift)0;
    float2 q = p - cloth.focus;
    float k = cloth.k;
    drift.at = q;
    drift.second = (0.0).xxx;
    if (u[2].z < 0.5)
    {
        drift.first = noiseSlope(q * 1.15, cloth.first, cloth.spin);
        drift.second = noiseSlope(q * 0.8 + 5.0, cloth.second, float2(cloth.spin.x, -cloth.spin.y));
    }
    else if (u[2].z < 1.5)
    {
        drift.first = noiseSlope(q * k * 0.2, cloth.first, cloth.spin);
        drift.second = noiseSlope(q * k * 0.43 + 5.0, cloth.second, cloth.spin);
    }
    else
    {
        drift.first = noiseSlope(q * 1.3, cloth.first, cloth.spin);
    }
    return drift;
}

/**
 * The cloth at a place: its height, 0 to 1, and its slope. Flat far from the
 * focus. The noises are far wider than a mark, so nearby they follow their
 * slope from where they were read.
 */
float3 clothAt(float2 p, Cloth cloth, Drift drift)
{
    float2 q = p - cloth.focus;
    float2 from = q - drift.at;
    float k = cloth.k;
    float h = 0.0;
    float2 slope = float2(0.0, 0.0);
    if (u[2].z < 0.5)
    {
        float2 dir = float2(-0.53, 0.85);
        float2 side = float2(-0.93, -0.36);
        float first = drift.first.x + dot(from, drift.first.yz) * 1.15;
        float second = drift.second.x + dot(from, drift.second.yz) * 0.8;
        float at = dot(q, dir) * k + 3.4 * first - cloth.turn;
        float more = dot(q, side) * k * 0.62 + 3.0 * second - cloth.turn + 1.0;
        float2 climb = dir * k + 3.4 * drift.first.yz;
        float2 across = side * k * 0.62 + 3.0 * drift.second.yz;
        float crest = 0.8 * exp(1.7 * (sin(at) - 1.0));
        float low = 0.24 * exp(1.2 * (sin(more) - 1.0));
        h = crest + low;
        slope = crest * 1.7 * cos(at) * climb + low * 1.2 * cos(more) * across;
    }
    else if (u[2].z < 1.5)
    {
        float big = drift.first.x + dot(from, drift.first.yz) * k * 0.2;
        float small = drift.second.x + dot(from, drift.second.yz) * k * 0.43;
        // The same as tanh of half of it.
        float bump = 1.0 - 2.0 / (exp(3.0 * (2.5 * big + 0.8 * small + 0.1)) + 1.0);
        h = 0.5 + 0.5 * bump;
        slope = 0.75 * (1.0 - bump * bump) * k * (0.5 * drift.first.yz + 0.344 * drift.second.yz);
    }
    else
    {
        float away = sqrt(dot(q, q) + 0.003);
        float first = drift.first.x + dot(from, drift.first.yz) * 1.3;
        float at = away * k + 1.5 * first - cloth.turn;
        h = exp(1.5 * (sin(at) - 1.0));
        slope = h * 1.5 * cos(at) * (q / away * k + 1.5 * drift.first.yz);
    }
    float calm = exp(-1.25 * dot(q, q));
    return float3(h * calm, slope * calm - 2.5 * q * h * calm);
}

/** How much light a place takes: some for its height, more on the face that looks at the sun. */
float toneOf(float h, float2 bend)
{
    return clamp(h * (0.25 + 0.5 * h) + 1.5 * dot(bend, float2(0.5, -0.75)), 0.0, 1.0);
}

/** How much of a mark of size `r` covers the place `at` from its middle. */
float markAt(float2 at, float r, float2 bend, float print)
{
    if (u[2].w < 0.5)
    {
        float drawn = max(r, print);
        return ramp(length(at) - drawn, 0.9 * print, -0.9 * print) * r * r / (drawn * drawn);
    }
    float lean = 0.5 + 1.9 * bend.x / (1.0 + abs(bend.x)) + 0.9 * bend.y / (1.0 + abs(bend.y));
    float2 way = float2(sin(lean), cos(lean)) * r * 1.5;
    float gap = length(at - way * clamp(dot(at, way) / max(dot(way, way), 1e-9), -1.0, 1.0));
    return stripe(gap, 0.62 * r, print) * min(r / print, 1.0);
}

float4 DotFieldPs(LiveVsOutput input) : SV_Target
{
    float2 frag = gl(input.position);
    float print = texel();
    float2 view = frame();
    Cloth cloth = (Cloth)0;
    cloth.turn = loopTurn();
    cloth.spin = float2(cos(cloth.turn), sin(cloth.turn));
    cloth.focus = (u[3].xy - 0.5) * view;
    cloth.k = TAU / (0.8 * u[4].y);
    cloth.first = seedOf(1u);
    cloth.second = seedOf(2u);

    // As tall as it can be with the rows still in order.
    float tall = 0.15 * u[4].x * u[4].y;
    float space = u[3].z;
    float2 grid = space * float2(0.8660254, 1.0);
    float2 p = (frag / u[0].xy - 0.5) * view;
    // Only the height moves, so the mark of a place is found along its own column.
    float2 base = p;
    float3 here = (0.0).xxx;
    // The noises are read once, where the place of a cloth of middle height would be.
    Drift drift = driftAt(p - float2(0.0, 0.4 * tall), cloth);
    for (int i = 0; i < 2; i++)
    {
        here = clothAt(base, cloth, drift);
        base.y -= clamp((base.y + tall * here.x - p.y) / max(1.0 + tall * here.z, 0.25), -0.12, 0.12);
    }

    float3 light = lerp(paletteStart(), palette(0.35, 4), 0.3 * toneOf(here.x, tall * here.yz));
    // A dot that stays inside its own column is looked for in that one only.
    bool one = u[2].w < 0.5 && 0.5 * space * u[3].w + 0.9 * print < 0.5 * grid.x;
    float column = floor(p.x / grid.x + (one ? 0.5 : 0.0));
    // Of a longer mark the three nearest places: the grid is made of triangles, and the
    // fourth is never within a mark's reach.
    float right = p.x / grid.x - column;
    float odd = 0.5 * (column - 2.0 * floor(column / 2.0));
    float2 row = float2(base.y / grid.y, base.y / grid.y) - float2(odd, 0.5 - odd);
    float2 nearRow = floor(row + 0.5);
    float2 farRow = nearRow + step(nearRow, row) * 2.0 - 1.0;
    for (int i = 0; i < (one ? 2 : 3); i++)
    {
        // The third is the nearer one of the two far places.
        bool second = one ? false : i == 1 || (i == 2 && right > 2.0 * abs(row.x - nearRow.x));
        float x = column + (second ? 1.0 : 0.0);
        float shift = second ? 0.5 - odd : odd;
        float y = shift + (second ? (i == 2 ? farRow.y : nearRow.y) : (i > 0 ? farRow.x : nearRow.x));
        float2 own = float2(x, y) * grid;
        float3 spot = clothAt(own, cloth, drift);
        float2 bend = tall * spot.yz;
        float tone = toneOf(spot.x, bend);
        float r = 0.5 * space * u[3].w * (0.3 + 0.7 * ramp(tone, 0.0, 0.75));
        float2 at = p - own - float2(0.0, tall * spot.x);
        at.y /= clamp(1.0 + tall * spot.z, 0.55, 1.25);
        float mark = markAt(at, r, bend, print);
        if (mark > 0.0) light = lerp(light, palette(0.24 + 0.76 * tone, 4), mark);
    }
    return present(light, frag);
}
