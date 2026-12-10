// What music looks like. u[0]: seconds, width by height, how loud the deep tones are, which
// picture. u[1..16]: 64 tones, 0 to 1. u[17..48]: 128 samples, -1 to 1.
cbuffer U : register(b0) { float4 u[64]; }

void vs(uint i : SV_VertexID, out float4 p : SV_Position, out float2 at : T) {
    at = float2((i << 1) & 2, i & 2);
    p = float4(at * float2(2, -2) + float2(-1, 1), 0, 1);
}
float hash(float2 p) {
    float3 q = frac(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}
float noise(float2 p) {
    float2 i = floor(p), f = frac(p);
    f = f * f * (3 - 2 * f);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x),
                lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y);
}
float fbm(float2 p) {
    float a = 0.5, s = 0;
    [loop] for (int i = 0; i < 5; i++) {
        s += a * noise(p);
        p = mul(float2x2(1.6, 1.2, -1.2, 1.6), p) + 17.3;
        a *= 0.5;
    }
    return s;
}
float3 rainbow(float t) {
    return 0.5 + 0.5 * cos(6.28318 * (t + float3(0.0, 0.33, 0.67)));
}
float bar(float x) {
    int i = clamp((int)x, 0, 63);
    return u[1 + i / 4][i % 4];
}
// Between the bars.
float tone(float x) {
    x = clamp(x * 64 - 0.5, 0, 63);
    float i = floor(x);
    return lerp(bar(i), bar(i + 1), smoothstep(0, 1, x - i));
}
float wave(float x) {
    x = clamp(x, 0, 1) * 127;
    int i = min((int)x, 126);
    float a = u[17 + i / 4][i % 4];
    float b = u[17 + (i + 1) / 4][(i + 1) % 4];
    return lerp(a, b, frac(x));
}

// Bars of light over dark glass.
float3 bars(float2 at, float t, float loud) {
    float3 c = float3(0.012, 0.018, 0.035) * (1.4 - at.y) + float3(0.02, 0.05, 0.11) * loud * exp(-abs(at.y - 0.66) * 4);
    float n = 64;
    float x = (at.x - 0.06) / 0.88;
    float ground = 0.68;
    if (x > 0 && x < 1) {
        float i = floor(x * n), f = frac(x * n);
        float v = bar(i);
        float w = smoothstep(0.08, 0.16, f) * smoothstep(0.92, 0.84, f);
        float h = v * 0.56 + 0.004;
        float3 k = lerp(float3(0.10, 0.50, 1.0), float3(0.75, 0.30, 1.0), i / n);
        float up = ground - at.y;
        if (up > 0) {
            float on = smoothstep(h, h - 0.004, up);
            c += w * on * k * (0.35 + 0.95 * up / 0.56 + 0.25 * step(h - 0.012, up));
            c += k * 0.20 * exp(-max(up - h, 0) * 22) * v;
        } else {
            // In the floor, upside down.
            float down = -up;
            float on = smoothstep(h * 0.55, h * 0.55 - 0.01, down);
            c += w * on * k * 0.30 * exp(-down * 9);
        }
    }
    c += float3(0.5, 0.7, 1.0) * 0.10 * exp(-abs(at.y - ground) * 420);
    return c;
}

// Smoke and petals that turn with the music.
float3 alchemy(float2 at, float t, float loud) {
    float2 p = (at - 0.5) * float2(u[0].y, 1) * 2;
    float r = length(p);
    float a = atan2(p.y, p.x);
    float turn = t * 0.12 + 0.6 * sin(t * 0.07);
    // Petals: the same picture several times around.
    float n = 6;
    float s = abs(frac((a + turn) / 6.28318 * n) - 0.5) * 2;
    float q = s / n * 6.28318;
    float2 z = float2(cos(q), sin(q)) * r;
    float zoom = 1.25 - 0.35 * loud;
    float2 w = z * zoom + float2(t * 0.06, -t * 0.09);
    float2 bend = float2(fbm(w * 1.6 + t * 0.10), fbm(w * 1.6 + 8.2 - t * 0.12));
    float f = fbm(w * 1.9 + 2.2 * bend);
    float v = tone(saturate(s * 0.85 + 0.05));
    float petal = exp(-abs(r - 0.25 - 0.75 * v - 0.12 * bend.x) * (9 - 5 * v));
    float3 c = rainbow(f * 1.2 + r * 0.22 - t * 0.035) * pow(f, 2.4) * (0.9 + 2.0 * loud);
    c += rainbow(0.15 + s * 0.35 + t * 0.05) * petal * (0.15 + 1.25 * v);
    c += float3(1.0, 0.95, 0.85) * exp(-r * (7 - 4 * loud)) * (0.12 + 0.95 * loud);
    float ring = exp(-abs(r - 0.15 - 0.95 * loud) * 26);
    c += rainbow(t * 0.06) * ring * 0.30 * loud;
    c *= smoothstep(1.9, 0.5, r);
    return 1 - exp(-c * 1.15);
}

// The sound itself, as light on a string, around a disk.
float3 ocean(float2 at, float t, float loud) {
    float2 p = (at - 0.5) * float2(u[0].y, 1) * 2;
    float3 c = float3(0.005, 0.010, 0.022);
    [loop] for (int i = 0; i < 5; i++) {
        float k = i / 4.0;
        float x = at.x + 0.05 * k * sin(t * 0.3 + i);
        float h = wave(x) * (0.85 - 0.12 * i) * smoothstep(0, 0.12, at.x) * smoothstep(1, 0.88, at.x);
        h += 0.10 * sin(at.x * (5 + i) + t * (0.6 + 0.17 * i) + i * 1.7) * (0.4 + loud);
        float d = abs(p.y * 0.9 + h + (k - 0.5) * 0.22);
        float3 color = lerp(float3(0.05, 0.75, 1.0), float3(0.65, 0.25, 1.0), k);
        c += color * (0.010 / (d + 0.006)) * (0.35 + 0.65 * loud) * 0.62;
        c += color * exp(-d * 9) * 0.05 * (0.3 + loud);
    }
    return 1 - exp(-c * 1.4);
}

float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float t = u[0].x, loud = u[0].z;
    float3 c = u[0].w < 0.5 ? bars(at, t, loud) : u[0].w < 1.5 ? alchemy(at, t, loud) : ocean(at, t, loud);
    c += (hash(sp.xy) - 0.5) / 255.0;
    return float4(c, 1);
}
