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
    float  OldTexAspect; // old texture width / height
    float  NewTexAspect; // new texture width / height
    float2 _Pad;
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

float2 cover_uv(float2 uv, float texAspect, float viewAspect)
{
    float ta = max(texAspect, 0.1);
    float va = max(viewAspect, 0.1);
    if (ta > va)
    {
        float s = va / ta;
        return float2((uv.x - 0.5) * s + 0.5, uv.y);
    }
    else
    {
        float s = ta / va;
        return float2(uv.x, (uv.y - 0.5) * s + 0.5);
    }
}

float3 sample_old(float2 uv)
{
    return OldTex.Sample(LinearClamp, saturate(cover_uv(uv, OldTexAspect, Aspect))).rgb;
}

float3 sample_new(float2 uv)
{
    return NewTex.Sample(LinearClamp, saturate(cover_uv(uv, NewTexAspect, Aspect))).rgb;
}

// 16-tap golden-angle bokeh blur for cinematic camera focus-pull (IrisBlur)
float3 sample_bokeh_blur(Texture2D tex, float2 uv, float texAspect, float radius)
{
    if (radius <= 0.0005)
    {
        return tex.Sample(LinearClamp, saturate(cover_uv(uv, texAspect, Aspect))).rgb;
    }
    float3 acc = float3(0.0, 0.0, 0.0);
    float totalW = 0.0;
    float golden = 2.39996323;
    float2 aspectScale = float2(1.0 / max(Aspect, 0.35), 1.0);

    [unroll]
    for (int i = 0; i < 16; ++i)
    {
        float fi = (float)i;
        float r = sqrt((fi + 0.5) / 16.0) * radius;
        float theta = fi * golden;
        float2 off = float2(cos(theta), sin(theta)) * r * aspectScale;
        float2 cuv = saturate(cover_uv(uv + off, texAspect, Aspect));
        float3 s = tex.Sample(LinearClamp, cuv).rgb;
        float w = 0.8 + 0.2 * dot(s, float3(0.299, 0.587, 0.114));
        acc += s * w;
        totalW += w;
    }
    return acc / max(totalW, 1e-4);
}

float4 PSMain(VSOut input) : SV_TARGET
{
    float2 uv = input.UV;
    float p = smoothstep(0.0, 1.0, Progress);

    float2 d = uv - OriginUV;
    d.x *= Aspect;
    float dist = length(d);
    float maxDist = length(float2(Aspect * 0.5, 0.5));

    float3 col;
    if (Mode == 1)
    {
        // LiquidRipple: strong multi-ring fluid water-drop wave expanding from OriginUV with chromatic refraction
        float envelope = sin(p * 3.14159265);
        float radius = p * (maxDist + 0.35);
        float d1 = dist - radius;
        float d2 = dist - radius * 0.72;
        float wave = sin(d1 * 32.0) * exp(-abs(d1) * 6.5)
                   + 0.45 * sin(d2 * 48.0) * exp(-abs(d2) * 8.0);

        float2 dir = normalize(d + float2(1e-5, 1e-5));
        float2 disp = dir * wave * 0.075 * envelope;
        disp.x /= max(Aspect, 0.35);

        float2 chroma = dir * (0.007 * envelope * exp(-abs(d1) * 7.0));
        chroma.x /= max(Aspect, 0.35);

        float3 cOld;
        cOld.r = sample_old(uv + disp + chroma).r;
        cOld.g = sample_old(uv + disp).g;
        cOld.b = sample_old(uv + disp - chroma).b;

        float3 cNew;
        cNew.r = sample_new(uv - disp * 0.65 + chroma).r;
        cNew.g = sample_new(uv - disp * 0.65).g;
        cNew.b = sample_new(uv - disp * 0.65 - chroma).b;

        float mask = 1.0 - smoothstep(radius - 0.14, radius + 0.05, dist);
        float crest = (exp(-abs(d1) * 20.0) * 0.16 + exp(-abs(d2) * 26.0) * 0.08) * envelope;
        col = lerp(cOld, cNew, mask) + crest;
    }
    else if (Mode == 2)
    {
        // InkContagion: organic FBM ink spread across screen
        float n = fbm(uv * float2(Aspect * 4.5, 4.5));
        float threshold = p * 1.35 - 0.15;
        float field = (dist * 0.35 + n * 0.78);
        float mask = 1.0 - smoothstep(threshold - 0.08, threshold + 0.04, field);

        float2 swirl = float2(n - 0.5, fbm(uv * 3.1 + 7.2) - 0.5) * 0.022 * sin(p * 3.14159265);
        swirl.x /= max(Aspect, 0.35);
        float3 cOld = sample_old(uv + swirl);
        float3 cNew = sample_new(uv - swirl * 0.5);
        col = lerp(cOld, cNew, mask);
    }
    else if (Mode == 3)
    {
        // RadialWipe: 360-degree clockwise angular sweep (clock/radar wipe) around OriginUV
        float envelope = sin(p * 3.14159265);
        float angle = frac(atan2(d.x, -d.y) / 6.2831853 + 1.0);
        float sweep = p * 1.12 - 0.06;
        float feather = 0.04;
        float mask = smoothstep(sweep + feather, sweep - feather, angle);

        float armDist = abs(angle - sweep);
        float armGlow = exp(-armDist * 38.0) * envelope;
        float2 tangent = normalize(float2(-d.y, d.x) + float2(1e-5, 1e-5));
        float2 refractOff = tangent * armGlow * 0.018;
        refractOff.x /= max(Aspect, 0.35);

        float3 cOld = sample_old(uv - refractOff);
        float3 cNew = sample_new(uv + refractOff * 0.6);
        float beam = armGlow * 0.18 * smoothstep(0.01, 0.08, dist);
        col = lerp(cOld, cNew, mask) + beam;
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

        float3 cOld = sample_old(uv + slideOld - refractOff);

        float2 newBase = uv + slideNew + refractOff;
        float chroma = band * 0.0045;
        float3 cNew;
        cNew.r = sample_new(newBase + float2(chroma, 0.0)).r;
        cNew.g = sample_new(newBase).g;
        cNew.b = sample_new(newBase - float2(chroma, 0.0)).b;

        float mask = 1.0 - smoothstep(-0.07, 0.07, edgeDist);
        float specular = band * 0.16;
        col = lerp(cOld, cNew, mask) + specular;
    }
    else if (Mode == 5)
    {
        // IrisBlur: full-screen cinematic camera aperture / bokeh focus-pull dissolve
        float envelope = pow(sin(p * 3.14159265), 1.25);
        float blurAmt = 0.042 * envelope;

        float2 oldUv = (uv - 0.5) / (1.0 + 0.045 * p) + 0.5;
        float2 newUv = (uv - 0.5) / (1.045 - 0.045 * p) + 0.5;

        float3 cOld = sample_bokeh_blur(OldTex, oldUv, OldTexAspect, blurAmt);
        float3 cNew = sample_bokeh_blur(NewTex, newUv, NewTexAspect, blurAmt);

        float mixT = smoothstep(0.18, 0.82, p);
        float vig = 1.0 - 0.22 * pow(saturate(dist / max(maxDist, 0.1)), 1.8) * envelope;
        col = lerp(cOld, cNew, mixT) * vig;
    }
    else
    {
        // Fade: smooth crossfade with micro-scale breath
        float zoom = 1.0 + (1.0 - p) * 0.015;
        float2 zUv = (uv - 0.5) / zoom + 0.5;
        float3 cOld = sample_old(uv);
        float3 cNew = sample_new(zUv);
        col = lerp(cOld, cNew, p);
    }

    float dither = (hash21(uv * Resolution) - 0.5) * DitherAmp;
    return float4(saturate(col + dither), 1.0);
}
