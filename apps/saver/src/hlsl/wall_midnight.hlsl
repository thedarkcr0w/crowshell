// The moon over mountains and a lake.
float ridge(float x, float n, float seed, float high) {
    float s = 0, a = 0.5;
    float q = x * n + seed * 13.7;
    [loop] for (int i = 0; i < 7; i++) {
        s += a * (1 - abs(2 * noise(float2(q, seed)) - 1));
        q = q * 2.03 + 7.1;
        a *= 0.48;
    }
    return s * high;
}
float3 sky(float2 p, float2 moon) {
    float3 c = lerp(float3(0.12, 0.21, 0.38), float3(0.010, 0.022, 0.065), smoothstep(-0.05, 0.60, p.y));
    float r = length(p - moon);
    c += float3(0.30, 0.42, 0.62) * (0.30 * exp(-r * 3.6) + 0.45 * exp(-r * 14));
    float px = 1 / u[0].w;
    float disk = smoothstep(0.062 + px, 0.062 - px, r);
    float3 face = float3(0.93, 0.95, 0.98) * (0.80 + 0.26 * fbm((p - moon) * 26 + 3, 5));
    c = lerp(c, face, disk);
    [loop] for (int k = 0; k < 3; k++) {
        float2 g = p * (90 + 70 * k);
        float2 cell = floor(g);
        float s = hash(cell + 17 * k);
        float2 d = frac(g) - 0.25 - 0.5 * hash2(cell + k);
        c += step(0.955, s) * (0.25 + 0.75 * hash(cell + 3)) * exp(-dot(d, d) * 110)
            * lerp(float3(0.8, 0.88, 1), float3(1, 0.9, 0.8), hash(cell + 9)) * smoothstep(0.02, 0.2, p.y) * (1 - disk);
    }
    // Thin clouds.
    float f = fbm(p * float2(2.2, 8.0) + 5, 6);
    c += float3(0.16, 0.22, 0.34) * 0.5 * smoothstep(0.50, 0.85, f) * exp(-abs(p.y - 0.20) * 5);
    return c;
}
float3 land(float2 p, float2 moon) {
    float px = 1 / u[0].w;
    float3 c = sky(p, moon);
    [loop] for (int i = 0; i < 4; i++) {
        float h = ridge(p.x, 0.9 + 0.5 * i, 2.0 + i, 0.46 - 0.095 * i) - 0.18 - 0.012 * i;
        float3 k = lerp(float3(0.105, 0.165, 0.29), float3(0.008, 0.014, 0.030), i / 3.0);
        // Mist between them, and the moon on their edges.
        k += float3(0.10, 0.15, 0.24) * exp(-max(p.y + 0.02, 0) * 14) * (1 - i / 3.0) * 0.8;
        float d = p.y - h;
        k += float3(0.16, 0.22, 0.34) * exp(d * 60) * exp(-abs(p.x - moon.x) * 1.6) * (1 - i * 0.25);
        c = lerp(c, k, smoothstep(px, -px, d));
    }
    return c;
}
float4 ps(float4 sp : SV_Position, float2 at : T) : SV_Target {
    float2 p = (at - 0.5) * float2(u[0].y, -1);
    float2 moon = float2(0.34, 0.25);
    const float shore = -0.17;
    float3 c;
    if (p.y > shore) {
        c = land(p, moon);
    } else {
        float down = shore - p.y;
        // Ripples, flatter the farther away.
        float far = 1 / (down + 0.045);
        float2 w = float2(p.x * far * 1.1, far * 2.6);
        float wave = (fbm(w * float2(1.0, 2.2) + 3, 4) - 0.47) * 0.035 * (0.25 + down * 5);
        float2 q = float2(p.x + wave * 0.6, shore + down * 0.95 + abs(wave));
        c = land(q, moon) * 0.62 * float3(0.80, 0.92, 1.0);
        float glint = exp(-abs(p.x - moon.x + wave * 3) * (7 - down * 9));
        c += float3(0.45, 0.55, 0.70) * glint * 0.42 * smoothstep(0.46, 0.66, fbm(w * float2(1.6, 4.5) + 8, 4));
        c += float3(0.05, 0.08, 0.12) * exp(-down * 60);
    }
    c *= 1 - 0.25 * dot(at - 0.5, at - 0.5) * 2;
    return float4(dither(c, sp.xy), 1);
}
