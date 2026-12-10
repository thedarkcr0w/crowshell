// Silk in the dark: black and violet.
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = (at - 0.5) * float2(u[0].y, -1);
    float3 c = lerp(float3(0.050, 0.030, 0.085), float3(0.008, 0.006, 0.016), smoothstep(0.1, 1.0, length(p * float2(0.75, 1) - float2(0.25, 0.1))));
    [loop] for (int i = 0; i < 7; i++) {
        float t = i / 6.0;
        float y = -0.30 + 0.085 * i + 0.16 * sin(p.x * (1.2 + 0.10 * i) + 0.6 + 0.55 * i) + 0.05 * sin(p.x * 3.1 + 2.1 * i);
        float d = p.y - y;
        float fold = d < 0 ? exp(d * 6.5) : exp(-d * 190);
        float shine = exp(-abs(d) * 320) * 0.75 + (d < 0 ? exp(d * 26) * 0.35 : 0);
        float along = 0.25 + 0.75 * pow(0.5 + 0.5 * sin(p.x * 1.3 + 1.1 * i + 0.8), 2);
        float3 k = lerp(float3(0.34, 0.16, 0.62), float3(0.62, 0.20, 0.46), t);
        c = lerp(c, c * 0.72, d < 0 ? saturate(exp(d * 5)) * 0.55 : 0);
        c += k * fold * 0.17 * along;
        c += (k * 0.6 + 0.28) * shine * 0.20 * along;
    }
    c = 1 - exp(-c * 1.5);
    return float4(dither(c, sp.xy), 1);
}
