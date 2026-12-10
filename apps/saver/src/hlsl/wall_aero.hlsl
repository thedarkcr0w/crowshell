// Light in deep blue, with bands of glass across it.
float band(float2 p, float a, float wide, float bend, float off) {
    float y = off + bend * sin(p.x * 1.15 + a) + 0.10 * sin(p.x * 2.6 + a * 2.0);
    float d = p.y - y;
    // Sharp on one side, soft on the other.
    return d > 0 ? exp(-d / (wide * 0.06)) : exp(d / wide);
}
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = (at - 0.5) * float2(u[0].y, -1);
    float2 l = p - float2(-0.05, -0.02);
    float r = length(l * float2(0.72, 1));
    float3 c = lerp(float3(0.22, 0.66, 0.90), float3(0.035, 0.26, 0.56), smoothstep(0.0, 0.55, r));
    c = lerp(c, float3(0.010, 0.075, 0.22), smoothstep(0.35, 1.05, r));
    // Rays.
    float a = atan2(l.y, l.x);
    float ray = fbm(float2(a * 3.2 + 4, 1.5), 4) * fbm(float2(a * 7.0 - 2, 8.5), 3);
    c += float3(0.16, 0.34, 0.42) * ray * smoothstep(0.02, 0.35, r) * exp(-r * 1.5);
    // The bands.
    float g = 0;
    g += 0.34 * band(p, 0.3, 0.16, 0.13, 0.05);
    g += 0.24 * band(p, 1.6, 0.22, 0.17, -0.12);
    g += 0.20 * band(float2(-p.x, p.y), 0.9, 0.20, 0.15, 0.20);
    g += 0.18 * band(float2(p.x, -p.y), 2.4, 0.26, 0.11, 0.22);
    c += float3(0.30, 0.72, 0.95) * g * (0.35 + 0.55 * exp(-r * r * 2.2));
    c += float3(0.85, 0.97, 1.0) * 0.42 * exp(-r * r * 16);
    // Spots of light, out of focus.
    [loop] for (int i = 0; i < 26; i++) {
        float2 h = hash2(float2(i, 3.0)) - 0.5;
        float s = 0.012 + 0.05 * pow(hash(float2(i, 9.0)), 2);
        float2 q = p - h * float2(u[0].y, 0.9);
        float e = length(q) / s;
        c += float3(0.35, 0.75, 1.0) * 0.07 * smoothstep(1.0, 0.82, e) * (0.5 + 0.5 * e) * hash(float2(i, 5));
    }
    c *= 1 - 0.35 * dot(at - 0.5, at - 0.5) * 2;
    c = 1.18 * c / (1 + 0.42 * c);
    return float4(dither(c, sp.xy), 1);
}
