// A shader over everything: `at` is 0 to 1 from the top left.
void vs(uint i : SV_VertexID, out float4 p : SV_Position, out float2 at : T) {
    at = float2((i << 1) & 2, i & 2);
    p = float4(at * float2(2, -2) + float2(-1, 1), 0, 1);
}
