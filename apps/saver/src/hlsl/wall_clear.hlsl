// Morning: water and air, hardly there.
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = (at - 0.5) * float2(u[0].y, -1);
    float px = 1 / u[0].w;
    float3 c = lerp(float3(0.95, 0.975, 0.985), float3(0.66, 0.83, 0.93), smoothstep(-0.5, 0.75, p.y + 0.25 * p.x));
    c = lerp(c, float3(0.80, 0.93, 0.90), 0.5 * smoothstep(0.2, 1.0, fbm(p * 1.4 + 3, 5)));
    c = lerp(c, float3(1.0, 0.97, 0.92), 0.65 * exp(-dot(p - float2(-0.55, 0.28), p - float2(-0.55, 0.28)) * 5));
    // Waves of glass, one in front of the other.
    [loop] for (int i = 0; i < 5; i++) {
        float y = -0.02 - 0.105 * i + (0.085 - 0.006 * i) * sin(p.x * (1.5 + 0.17 * i) + 1.7 * i) + 0.02 * sin(p.x * 4.2 + i * 2.0);
        float d = p.y - y;
        float inside = smoothstep(px, -px, d);
        float3 k = lerp(float3(0.62, 0.84, 0.90), float3(0.17, 0.52, 0.70), i / 4.0);
        c = lerp(c, lerp(k, c, 0.35 + 0.30 * saturate(-d * 3)), inside * 0.75);
        c += 0.35 * exp(-abs(d) / (2.5 * px)) * inside;
        c += 0.16 * exp(d * 24) * inside;
    }
    return float4(dither(c, sp.xy), 1);
}
