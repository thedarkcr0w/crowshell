// A green hill under a summer sky.
float cloud(float2 p) {
    float2 w = float2(fbm(p * 0.9 + 3.1, 5), fbm(p * 0.9 + 11.7, 5));
    float big = fbm(p * 0.55 + 0.4 * w + 2.0, 4);
    float f = fbm(p * 1.3 + 1.2 * w, 8);
    return smoothstep(0.46, 0.80, f * 0.72 + big * 0.42);
}
float hill(float x) {
    return 0.335 + 0.085 * cos((x - 0.62) * 2.1) + 0.012 * sin(x * 5.3 + 1.0);
}
float back(float x) {
    return 0.335 + 0.030 * sin(x * 2.6 + 2.9) + 0.012 * sin(x * 6.1);
}
float3 grass(float2 p, float line_, float far, float3 tint) {
    // As seen along the ground: finer the farther away.
    float down = max(line_ - p.y, 0);
    float d = 1 / (down * 1.6 + far);
    float2 g = float2(p.x * d, d * 1.4);
    float soft = fbm(g * 1.3 + 4, 4);
    float tuft = fbm(g * float2(26, 9), 5);
    float blade = noise(g * float2(190, 60)) * 0.6 + noise(g * float2(420, 120)) * 0.4;
    float near = saturate(down * 3.2);
    float3 c = tint * (0.70 + 0.45 * soft + 0.25 * (tuft - 0.5) + lerp(0.05, 0.30, near) * (blade - 0.5));
    // The sun lies on the slope in bands; the shade of clouds.
    c *= 0.86 + 0.34 * smoothstep(0.35, 0.65, fbm(g * float2(0.35, 0.5) + 9, 3));
    c += float3(0.16, 0.13, 0.0) * exp(-down * 26) * 0.8;
    // Flowers.
    float2 cell = floor(g * float2(70, 24));
    float f = hash(cell + 5);
    float2 q = frac(g * float2(70, 24)) - 0.5;
    float patch_ = smoothstep(0.48, 0.66, fbm(g * 2.1 + 31, 4));
    c = lerp(c, float3(0.98, 0.88, 0.25), step(0.90, f) * patch_ * smoothstep(0.38, 0.15, length(q)) * 0.85);
    return c;
}
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = float2((at.x - 0.5) * u[0].y, 1 - at.y);
    float px = 1 / u[0].w;
    float up = saturate((p.y - 0.30) / 0.70);
    float3 c = lerp(float3(0.66, 0.84, 0.97), float3(0.13, 0.36, 0.80), pow(up, 0.62));
    // Clouds, smaller towards the horizon.
    float d = 1 / (up * 0.9 + 0.28);
    float2 q = float2(p.x * d * 1.15 + 7.3, d * 1.9 + 1.0);
    float k = cloud(q);
    float lit = saturate(k - cloud(q + float2(-0.07, -0.16)) * 0.75 + 0.35);
    float3 white = lerp(float3(0.74, 0.80, 0.90), float3(1.0, 1.0, 1.0), lit);
    c = lerp(c, white, k * 0.96 * smoothstep(-0.02, 0.16, up) );
    // Haze.
    c = lerp(c, float3(0.80, 0.90, 0.97), exp(-up * 9) * 0.55);
    float b = back(p.x), h = hill(p.x);
    float3 farther = grass(p, b, 0.16, float3(0.40, 0.58, 0.22));
    c = lerp(c, lerp(farther, float3(0.62, 0.78, 0.80), 0.25), smoothstep(b + px, b - px, p.y));
    float3 here = grass(p, h, 0.20, float3(0.36, 0.60, 0.10));
    // The slope that looks away from the sun.
    here *= 1.0 - 0.30 * smoothstep(0.1, 0.9, p.x * 0.6 + 0.10);
    c = lerp(c, here, smoothstep(h + px, h - px, p.y));
    c = pow(saturate(c), 0.95);
    return float4(dither(c, sp.xy), 1);
}
