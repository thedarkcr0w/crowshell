// Darkens what is there: u[0].x, how much.
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    return float4(0, 0, 0, u[0].x);
}
