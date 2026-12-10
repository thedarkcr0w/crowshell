// Shared by all shaders.
cbuffer U : register(b0) { float4 u[64]; }
Texture2D t0 : register(t0);
Texture2D t1 : register(t1);
SamplerState s0 : register(s0);
SamplerState s1 : register(s1);

float hash(float2 p) {
    float3 q = frac(float3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}
float2 hash2(float2 p) {
    return float2(hash(p), hash(p + 41.7));
}
// Smooth noise, 0 to 1.
float noise(float2 p) {
    float2 i = floor(p), f = frac(p);
    f = f * f * f * (f * (f * 6 - 15) + 10);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x),
                lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y);
}
float fbm(float2 p, int n) {
    float a = 0.5, s = 0;
    [loop] for (int i = 0; i < n; i++) {
        s += a * noise(p);
        p = mul(float2x2(1.6, 1.2, -1.2, 1.6), p) + 17.3;
        a *= 0.5;
    }
    return s;
}
// A color of the rainbow, soft.
float3 rainbow(float t) {
    return 0.5 + 0.5 * cos(6.28318 * (t + float3(0.0, 0.33, 0.67)));
}
// Smooth slopes of color have steps; a little noise hides them.
float3 dither(float3 c, float2 p) {
    return c + (hash(p) - 0.5) / 255.0;
}
