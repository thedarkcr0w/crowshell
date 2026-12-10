// What is behind: the picture t0, or the dark (u[0].x is 0). u[1]: its color.
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    if (u[0].x > 0.5) return float4(t0.SampleLevel(s0, at, 0).rgb, 1);
    float2 p = at - float2(0.5, 0.42);
    float3 c = u[1].rgb * (1.1 - 1.5 * dot(p, p)) * (0.8 + 0.4 * fbm(at * 3, 4));
    return float4(dither(max(c, 0), sp.xy), 1);
}
