// Layers of dark paper.
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = (at - 0.5) * float2(u[0].y, -1);
    float px = 1 / u[0].w;
    float3 c = float3(0.085, 0.09, 0.10) + 0.05 * (p.y + 0.5);
    [loop] for (int i = 0; i < 6; i++) {
        float a = 0.50 + 0.11 * i;
        float2 q = float2(cos(a) * p.x + sin(a) * p.y, cos(a) * p.y - sin(a) * p.x);
        float y = 0.46 - 0.21 * i + 0.14 * sin(q.x * 1.5 + 1.3 * i);
        float d = q.y - y;
        float inside = smoothstep(px, -px, d);
        float shade = d > 0 ? exp(-d * 17) * 0.55 : 0;
        float3 k = lerp(float3(0.175, 0.18, 0.195), float3(0.055, 0.058, 0.066), i / 5.0);
        k *= 1 + 0.35 * exp(d * 5.0) + 0.10 * (p.x + p.y);
        c = lerp(c * (1 - shade), k, inside);
        c += 0.10 * exp(-abs(d + 1.2 * px) / (1.6 * px)) * inside;
    }
    c *= 0.985 + 0.03 * hash(sp.xy * 0.71);
    return float4(dither(c, sp.xy), 1);
}
