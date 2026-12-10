// Solid things in space. u[0..3]: view and projection, by rows; u[4]: the eye, and how
// shiny; u[5].x: how bright.
void vs(float3 p : A0, float3 n : A1, float3 c : A2,
        out float4 o : SV_Position, out float3 w : W, out float3 m : N, out float3 k : K) {
    float4 v = float4(p, 1);
    o = float4(dot(u[0], v), dot(u[1], v), dot(u[2], v), dot(u[3], v));
    w = p;
    m = n;
    k = c;
}
// What a shiny thing mirrors: a dark room with two lamps.
float3 room(float3 d) {
    float3 c = lerp(float3(0.02, 0.02, 0.03), float3(0.16, 0.18, 0.22), saturate(d.y * 0.5 + 0.5));
    c += 1.6 * smoothstep(0.80, 0.97, dot(d, normalize(float3(-0.5, 0.75, -0.45))));
    c += float3(0.5, 0.6, 0.9) * smoothstep(0.75, 0.98, dot(d, normalize(float3(0.8, 0.1, -0.5))));
    return c;
}
float4 ps(float4 o : SV_Position, float3 w : W, float3 m : N, float3 k : K) : SV_Target {
    float3 v = normalize(u[4].xyz - w);
    float3 n = normalize(m);
    if (dot(n, v) < 0) n = -n;
    float3 l = normalize(float3(-0.45, 0.8, -0.6));
    float sun = saturate(dot(n, l)) * 0.75 + saturate(dot(n, float3(0.7, -0.1, -0.5))) * 0.25;
    float rim = pow(1 - saturate(dot(n, v)), 4);
    float3 c = k * (0.22 + 1.2 * sun);
    c += u[4].w * room(reflect(-v, n)) * lerp(0.25 + 0.4 * k, 1, rim);
    return float4(c * u[5].x, 1);
}
