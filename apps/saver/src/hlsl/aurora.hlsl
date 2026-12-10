// u[0]: seconds, width by height, how strong.
float veil(float2 p, float t) {
    float2 q = p + 0.55 * float2(noise(p * 1.1 + t * 0.10), noise(p * 1.3 - t * 0.08 + 9));
    float band = abs(noise(q * float2(1.5, 0.8) + float2(t * 0.07, 3)) - 0.5) * 2;
    float fine = noise(q * float2(7, 3.0) + float2(t * 0.35, 0));
    return pow(saturate(1 - band * 1.7), 3) * (0.45 + 0.75 * fine);
}
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float t = u[0].x;
    float2 p = (at - float2(0.5, 1)) * float2(u[0].y, -1);
    // The sky, darker above.
    float3 c = lerp(float3(0.020, 0.055, 0.085), float3(0.003, 0.006, 0.020), saturate(p.y * 1.1));
    // Stars.
    float2 g = p * 150;
    float2 cell = floor(g);
    float star = hash(cell + 7);
    if (star > 0.965) {
        float2 d = frac(g) - 0.2 - 0.6 * hash2(cell);
        float tw = 0.65 + 0.35 * sin(t * (1 + 3 * hash(cell + 3)) + 40 * star);
        c += (star - 0.965) * 28 * tw * exp(-dot(d, d) * 90) * smoothstep(0.16, 0.5, p.y);
    }
    // The veils: sheets of light, one above the other.
    float3 d = normalize(float3(p.x, p.y * 0.95 + 0.02, 0.8));
    float3 sum = 0, soft = 0;
    float jitter = hash(sp.xy) * 0.9;
    const int N = 44;
    [loop] for (int i = 0; i < N; i++) {
        float f = (i + jitter) / N;
        float high = 0.75 + 0.75 * pow(f, 1.35);
        float2 q = d.xz * (high / (d.y * 1.6 + 0.28));
        float v = veil(q * 1.7 + float2(t * 0.02, 0), t);
        float3 k = lerp(float3(0.10, 0.95, 0.50), float3(0.12, 0.65, 0.80), smoothstep(0.0, 0.45, f));
        k = lerp(k, float3(0.58, 0.22, 0.85), smoothstep(0.40, 0.95, f));
        soft = lerp(soft, v * k, 0.55);
        sum += soft * exp(-f * 2.3) * smoothstep(0, 0.10, f);
    }
    c += sum * 0.12 * u[0].z * smoothstep(0.0, 0.30, p.y + 0.05);
    // Hills, and the light that lies on them.
    float far = 0.13 + 0.075 * fbm(float2(p.x * 2.4 + 5, 2), 5);
    float near = 0.02 + 0.12 * fbm(float2(p.x * 1.7 + 21, 7), 6);
    c = lerp(c, float3(0.004, 0.016, 0.022) + sum * 0.004, smoothstep(far + 0.002, far - 0.002, p.y));
    c = lerp(c, float3(0.001, 0.004, 0.006), smoothstep(near + 0.002, near - 0.002, p.y));
    c = 1 - exp(-c * 1.35);
    return float4(dither(c, sp.xy), 1);
}
