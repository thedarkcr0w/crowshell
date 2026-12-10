// Two pictures, one fading into the other. u[0]: width by height of the screen, and how far
// the second one is; u[1], u[2]: width by height, zoom and where to, of each picture.
float3 one(Texture2D t, float2 at, float4 m) {
    float k = u[0].x / m.x; // how much wider the screen is than the picture
    // Behind it the picture itself, filling the screen, dim and blurred.
    float2 b = (at - 0.5) * float2(min(k, 1), min(1 / k, 1)) / 1.1 + 0.5;
    float3 c = 0;
    [unroll] for (int i = 0; i < 8; i++) {
        float a = i * 0.785 + 0.3;
        c += t.SampleLevel(s0, b + 0.03 * float2(cos(a), sin(a)), 5).rgb / 8;
    }
    c *= 0.28;
    float2 p = (at - 0.5) * float2(max(k, 1), max(1 / k, 1)) / m.y + m.zw + 0.5;
    float2 inside = step(0, p) * step(p, 1);
    return lerp(c, t.SampleBias(s0, p, -0.4).rgb, inside.x * inside.y);
}
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float3 a = one(t0, at, u[1]), b = one(t1, at, u[2]);
    return float4(dither(lerp(a, b, smoothstep(0, 1, u[0].y)), sp.xy), 1);
}
