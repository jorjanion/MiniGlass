// MiniGlass - Wallpaper Transition HLSL Shaders
// Supports Fade (0), LiquidRipple (1), InkContagion (2), RadialWipe (3), GlassSlide (4), IrisBlur (5).

cbuffer TransitionParams : register(b0)
{
    float2 Resolution;
    float2 OriginUV;     // Transition epicenter (0..1)
    float  Progress;     // 0.0 -> 1.0
    uint   Mode;         // 0=Fade, 1=LiquidRipple, 2=InkContagion, 3=RadialWipe, 4=GlassSlide, 5=IrisBlur
    float  Aspect;       // width / height
    float  DitherAmp;    // OLED anti-banding dither
};

Texture2D    OldTex      : register(t0);
Texture2D    NewTex      : register(t1);
SamplerState LinearClamp : register(s0);

struct VSOut
{
    float4 Pos : SV_POSITION;
    float2 UV  : TEXCOORD0;
};

VSOut VSMain(uint vid : SV_VertexID)
{
    VSOut o;
    float2 uv = float2((vid << 1) & 2, vid & 2);
    o.UV = uv;
    o.Pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float hash21(float2 p)
{
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float noise2(float2 p)
{
    float2 i = floor(p);
    float2 f = frac(p);
    f = f * f * (3.0 - 2.0 * f);
    float a = hash21(i);
    float b = hash21(i + float2(1.0, 0.0));
    float c = hash21(i + float2(0.0, 1.0));
    float d = hash21(i + float2(1.0, 1.0));
    return lerp(lerp(a, b, f.x), lerp(c, d, f.x), f.y);
}

float fbm(float2 p)
{
    float v = 0.0;
    float amp = 0.5;
    for (int i = 0; i < 4; ++i)
    {
        v += amp * noise2(p);
        p *= 2.03;
        amp *= 0.5;
    }
    return v;
}

float3 sample_soft_blur(Texture2D tex, float2 uv, float radius)
{
    float2 r = float2(radius / max(Aspect, 0.5), radius);
    float3 acc = tex.Sample(LinearClamp, saturate(uv)).rgb * 0.28;
    acc += tex.Sample(LinearClamp, saturate(uv + float2(r.x, 0.0))).rgb * 0.14;
    acc += tex.Sample(LinearClamp, saturate(uv - float2(r.x, 0.0))).rgb * 0.14;
    acc += tex.Sample(LinearClamp, saturate(uv + float2(0.0, r.y))).rgb * 0.14;
    acc += tex.Sample(LinearClamp, saturate(uv - float2(0.0, r.y))).rgb * 0.14;
    acc += tex.Sample(LinearClamp, saturate(uv + r * 0.7)).rgb * 0.04;
    acc += tex.Sample(LinearClamp, saturate(uv - r * 0.7)).rgb * 0.04;
    acc += tex.Sample(LinearClamp, saturate(uv + float2(r.x, -r.y) * 0.7)).rgb * 0.04;
    acc += tex.Sample(LinearClamp, saturate(uv + float2(-r.x, r.y) * 0.7)).rgb * 0.04;
    return acc;
}

float4 PSMain(VSOut input) : SV_TARGET
{
    float2 uv = input.UV;
    float p = smoothstep(0.0, 1.0, Progress);

    float2 d = uv - OriginUV;
    d.x *= Aspect;
    float dist = length(d);

    float3 col;
    if (Mode == 1)
    {
        // LiquidRipple: fluid concentric wave expanding from OriginUV
        float radius = p * 1.45;
        float wave = sin((dist - radius) * 28.0) * exp(-abs(dist - radius) * 9.0);
        float envelope = sin(p * 3.14159265);
        float2 disp = normalize(d + 1e-5) * wave * 0.025 * envelope;

        float3 cOld = OldTex.Sample(LinearClamp, saturate(uv + disp)).rgb;
        float3 cNew = NewTex.Sample(LinearClamp, saturate(uv - disp * 0.6)).rgb;
        float mask = 1.0 - smoothstep(radius - 0.14, radius + 0.04, dist);
        float crest = exp(-abs(dist - radius) * 24.0) * 0.12 * envelope;
        col = lerp(cOld, cNew, mask) + crest;
    }
    else if (Mode == 2)
    {
        // InkContagion: organic FBM ink spread across screen
        float n = fbm(uv * float2(Aspect * 4.5, 4.5));
        float threshold = p * 1.35 - 0.15;
        float field = (dist * 0.45 + n * 0.75);
        float mask = 1.0 - smoothstep(threshold - 0.08, threshold + 0.04, field);

        float2 swirl = float2(n - 0.5, fbm(uv * 3.1 + 7.2) - 0.5) * 0.018 * sin(p * 3.14159265);
        float3 cOld = OldTex.Sample(LinearClamp, saturate(uv + swirl)).rgb;
        float3 cNew = NewTex.Sample(LinearClamp, saturate(uv - swirl * 0.5)).rgb;
        col = lerp(cOld, cNew, mask);
    }
    else if (Mode == 3)
    {
        // RadialWipe: soft luminous radial reveal
        float maxDist = length(float2(Aspect, 1.0));
        float radius = p * (maxDist + 0.15);
        float mask = 1.0 - smoothstep(radius - 0.12, radius + 0.02, dist);
        float3 cOld = OldTex.Sample(LinearClamp, uv).rgb;
        float3 cNew = NewTex.Sample(LinearClamp, uv).rgb;
        float rim = exp(-abs(dist - radius) * 26.0) * 0.08 * sin(p * 3.14159265);
        col = lerp(cOld, cNew, mask) + rim;
    }
    else if (Mode == 4)
    {
        // GlassSlide: refractive glass pane sweep with subtle parallax & chromatic rim
        float envelope = sin(p * 3.14159265);
        float sweep = uv.x * 0.84 + uv.y * 0.16;
        float front = lerp(-0.18, 1.18, p);
        float edgeDist = sweep - front;
        float band = exp(-abs(edgeDist) * 18.0) * envelope;

        float2 slideOld = float2(-p * 0.045, 0.0);
        float2 slideNew = float2((1.0 - p) * 0.045, 0.0);
        float2 refractOff = float2(band * 0.026, band * 0.008);

        float3 cOld = OldTex.Sample(LinearClamp, saturate(uv + slideOld - refractOff)).rgb;

        float2 newBase = saturate(uv + slideNew + refractOff);
        float chroma = band * 0.0045;
        float3 cNew;
        cNew.r = NewTex.Sample(LinearClamp, saturate(newBase + float2(chroma, 0.0))).r;
        cNew.g = NewTex.Sample(LinearClamp, newBase).g;
        cNew.b = NewTex.Sample(LinearClamp, saturate(newBase - float2(chroma, 0.0))).b;

        float mask = 1.0 - smoothstep(-0.07, 0.07, edgeDist);
        float specular = band * 0.16;
        col = lerp(cOld, cNew, mask) + specular;
    }
    else if (Mode == 5)
    {
        // IrisBlur: cinematic aperture iris dissolve with depth-of-field edge blur
        float envelope = sin(p * 3.14159265);
        float maxDist = length(float2(Aspect * 0.55, 0.55)) + 0.18;
        float radius = p * maxDist;
        float rimDist = dist - radius;
        float mask = 1.0 - smoothstep(-0.18, 0.08, rimDist);

        float blurAmt = (0.003 + 0.012 * exp(-abs(rimDist) * 8.0)) * envelope;
        float3 cOld = sample_soft_blur(OldTex, uv, blurAmt);
        float3 cNew = sample_soft_blur(NewTex, uv, blurAmt * 0.75);

        float halo = exp(-abs(rimDist) * 20.0) * 0.10 * envelope;
        col = lerp(cOld, cNew, mask) + halo;
    }
    else
    {
        // Fade: smooth crossfade with micro-scale breath
        float zoom = 1.0 + (1.0 - p) * 0.015;
        float2 zUv = (uv - 0.5) / zoom + 0.5;
        float3 cOld = OldTex.Sample(LinearClamp, uv).rgb;
        float3 cNew = NewTex.Sample(LinearClamp, saturate(zUv)).rgb;
        col = lerp(cOld, cNew, p);
    }

    float dither = (hash21(uv * Resolution) - 0.5) * DitherAmp;
    return float4(saturate(col + dither), 1.0);
}
