// Corners: where on the screen (-1 to 1), where in the bubble (-1 to 1), radius in pixels,
// which bubble, seconds. t0: what is behind. u[0]: the screen's size in pixels.
void vs(float2 p : A0, float2 q : A1, float3 m : A2,
        out float4 o : SV_Position, out float2 at : Q, nointerpolation out float3 k : K) {
    o = float4(p, 0.5, 1);
    at = q;
    k = m;
}
float4 ps(float4 o : SV_Position, float2 q : Q, nointerpolation float3 m : K) : SV_Target {
    float r = length(q);
    float edge = saturate((1 - r) * m.x + 0.5);
    if (edge <= 0) discard;
    float z = sqrt(saturate(1 - r * r));
    float t = m.z;
    // Through it, things bend a little, more at its edge.
    float2 uv = o.xy / u[0].xy - q * pow(r, 5) * 0.10 * m.x / u[0].xy * 2;
    float3 behind = t0.SampleLevel(s0, uv, 0).rgb;
    float rim = pow(1 - z, 2.2);
    // The colors of a thin film, thicker below and flowing.
    float flow = fbm(q * 1.6 + float2(t * 0.10, -t * 0.14) + m.y * 9, 4);
    float film = 1.1 + 0.9 * q.y + 1.5 * flow + 1.7 * rim + m.y * 3;
    float3 tint = rainbow(film * 0.8 + t * 0.03);
    tint = lerp(dot(tint, 1.0 / 3), tint, 1.25);
    float3 c = behind * (1 - 0.30 * rim);
    c += tint * (0.11 + 0.95 * rim) * 0.85;
    // The sky in it, above left, and upside down below right.
    float2 a = (q - float2(-0.42, -0.50)) * float2(1.0, 1.4);
    a = mul(float2x2(0.8, -0.6, 0.6, 0.8), a);
    c += 0.85 * smoothstep(0.30, 0.02, length(a * float2(0.75, 1.5)));
    float2 b = q - float2(0.46, 0.55);
    b = mul(float2x2(0.8, -0.6, 0.6, 0.8), b);
    c += 0.28 * smoothstep(0.22, 0.02, length(b * float2(0.7, 1.7)));
    c += 0.35 * pow(saturate(1 - abs(r - 0.965) * 22), 2);
    return float4(c * edge, edge);
}
