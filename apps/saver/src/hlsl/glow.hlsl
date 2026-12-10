// Light: a stripe or spot, brightest in its middle. Corners: where on the screen, where in
// the light (-1 to 1), its color.
void vs(float2 p : A0, float2 q : A1, float3 c : A2,
        out float4 o : SV_Position, out float2 at : Q, out float3 k : K) {
    o = float4(p, 0.5, 1);
    at = q;
    k = c;
}
float4 ps(float4 o : SV_Position, float2 q : Q, float3 k : K) : SV_Target {
    float a = saturate(1 - dot(q, q));
    return float4(k * (a * a), 0);
}
