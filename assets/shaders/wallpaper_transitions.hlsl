// MiniGlass — Wallpaper Transition HLSL Shaders
// Supports Fade (0), LiquidRipple (1), InkContagion (2), RadialWipe (3).

cbuffer TransitionParams : register(b0)
{
    float2 Resolution;
    float2 OriginUV;     // Transition epicenter (0..1)
    float  Progress;     // 0.0 -> 1.0
    uint   Mode;         // 0=Fade, 1=LiquidRipple, 2=InkContagion, 3=RadialWipe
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
        col = lerp(cOld, cNew, mask);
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
