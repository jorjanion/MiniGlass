// MiniGlass — Liquid Glass Composition Shader (D3D11 SM 4.0 / 5.0)
// Renders SDF rounded glass panels with Fresnel edge refraction, chromatic rim
// dispersion, directional specular highlights, adaptive tint, and OLED dithering.

cbuffer GlassConstants : register(b0)
{
    float2 Resolution;       // Surface pixel dimensions (w, h)
    float2 PanelOrigin;      // Top-left of glass panel in pixels
    float2 PanelSize;        // Width, height of glass panel in pixels
    float  CornerRadius;     // Corner radius in pixels
    float  Time;             // Elapsed animation time (seconds)

    float4 TintColor;        // Base glass tint (RGB + opacity)
    float4 AccentColor;      // Adaptive/manual accent color (RGB + glow strength)
    float4 SpecularColor;    // Rim highlight color (RGB + intensity)

    float  RefractionStrength; // Fresnel edge refraction strength (0.0 for Matte/OLED)
    float  ChromaticStrength;  // Subtle RGB dispersion on bevel edge
    float  NoiseDither;        // Anti-banding dither amplitude (default ~1.0/255.0)
    float  HoverProgress;      // 0..1 interactive hover boost

    float2 CursorPos;        // Cursor position in surface pixels for subtle spotlight
    float  BlurMix;          // 0..1 blend with backdrop sample
    float  IsOledPure;       // 1.0 when OLED Pure mode limits peak luminance

    float4 BackdropUvRect;   // (uv_x, uv_y, uv_w, uv_h) for live sub-rect sampling
};

Texture2D    BackdropTex : register(t0);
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

float sdRoundedBox(float2 p, float2 b, float r)
{
    float2 q = abs(p) - b + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

// Fast interleaved gradient noise for OLED anti-banding dithering
float interleavedGradientNoise(float2 pos)
{
    float3 magic = float3(0.06711056, 0.00583715, 52.9829189);
    return frac(magic.z * frac(dot(pos, magic.xy)));
}

float4 PSMain(VSOut input) : SV_TARGET
{
    float2 px = input.UV * Resolution;
    float2 halfSize = PanelSize * 0.5;
    float2 center = PanelOrigin + halfSize;
    float2 rel = px - center;

    float radius = min(CornerRadius, min(halfSize.x, halfSize.y));
    float dist = sdRoundedBox(rel, halfSize, radius);

    // Soft outer ambient shadow that strictly reaches 0.0 before the window edge (no square halo!)
    float glassPresence = saturate(max(TintColor.a, BlurMix) * 4.0);
    float aa = 1.15;
    float inside = 1.0 - smoothstep(-aa, aa, dist);
    float edgeMargin = max(min(PanelOrigin.x, PanelOrigin.y), 1.0);
    float shadowExtent = max(min(edgeMargin - 1.0, 9.5), 1.0);
    float shadowNorm = saturate(max(dist, 0.0) / shadowExtent);
    float shadowFade = (1.0 - shadowNorm) * (1.0 - shadowNorm);
    float outerShadow = exp(-max(dist, 0.0) * 0.24) * shadowFade * step(0.0, dist) * 0.30 * (1.0 - IsOledPure * 0.85) * glassPresence;

    if (inside <= 0.001 && outerShadow <= 0.001)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    // Distance inward from border (0 at border, positive inward)
    float edgeDepth = max(-dist, 0.0);
    float bevelWidth = max(14.0, min(halfSize.x, halfSize.y) * 0.35);
    float rimFactor = 1.0 - saturate(edgeDepth / bevelWidth);
    float fresnel = pow(rimFactor, 2.4);

    // Outward normal approximation on rounded box
    float2 norm = normalize(rel / max(halfSize, float2(1.0, 1.0)) + float2(1e-5, 1e-5));

    // Fresnel edge refraction + subtle chromatic dispersion
    float2 refractOffset = -norm * fresnel * RefractionStrength * 18.0 / max(Resolution, float2(1.0, 1.0));
    float2 chromaOffset = norm * fresnel * ChromaticStrength * 3.5 / max(Resolution, float2(1.0, 1.0));

    float2 baseUv = BackdropUvRect.xy + input.UV * BackdropUvRect.zw;
    float2 refractUv = refractOffset * BackdropUvRect.zw;
    float2 chromaUv = chromaOffset * BackdropUvRect.zw;

    float3 bg;
    bg.r = BackdropTex.Sample(LinearClamp, saturate(baseUv + refractUv + chromaUv)).r;
    bg.g = BackdropTex.Sample(LinearClamp, saturate(baseUv + refractUv)).g;
    bg.b = BackdropTex.Sample(LinearClamp, saturate(baseUv + refractUv - chromaUv)).b;

    // Combine backdrop blur with glass tint without leaking wallpaper when BlurMix == 0.0
    float bgWeight = BlurMix * (1.0 - TintColor.a);
    float bodyWeight = bgWeight + TintColor.a;
    float3 glassBody = bodyWeight > 1e-4
        ? (bg * bgWeight + TintColor.rgb * TintColor.a) / bodyWeight
        : TintColor.rgb;

    // Subtle cursor-following liquid specular sheen
    float cursorDist = length(px - CursorPos);
    float cursorGlow = exp(-cursorDist * 0.012) * (0.08 + 0.09 * HoverProgress) * (1.0 - IsOledPure * 0.65) * glassPresence;
    glassBody += AccentColor.rgb * cursorGlow * AccentColor.a;

    // Top-left primary light + bottom-right subtle bounce specular rim
    float2 lightDir = normalize(float2(-0.62, -0.78));
    float dirSpec = saturate(dot(norm, lightDir) * 0.5 + 0.5);
    float bounceSpec = saturate(dot(norm, -lightDir));

    float hairline = 1.0 - smoothstep(0.0, 1.65, abs(dist + 0.75));
    float innerRim = pow(1.0 - saturate(edgeDepth / 6.0), 1.8);

    float specAmount = (hairline * (0.35 + 0.65 * dirSpec) + innerRim * 0.22 * (dirSpec + 0.35 * bounceSpec))
                       * SpecularColor.a;
    if (IsOledPure > 0.5)
    {
        specAmount *= 0.28; // Gentle low-luminance hairline for OLED burn-in safety
    }

    float3 litGlass = glassBody + SpecularColor.rgb * specAmount;

    // Subtle ambient accent tint along bottom inner glow
    float bottomGlow = saturate((rel.y / max(halfSize.y, 1.0)) * 0.5 + 0.5) * fresnel * 0.14 * AccentColor.a * glassPresence;
    litGlass += AccentColor.rgb * bottomGlow;

    // Triangular OLED anti-banding dither
    float dither = (interleavedGradientNoise(px + frac(Time) * 17.0) - 0.5) * NoiseDither;
    litGlass = saturate(litGlass + dither);

    float bodyAlpha = saturate(lerp(BlurMix * 0.86, 1.0, TintColor.a)) * inside;
    float finalAlpha = max(bodyAlpha, outerShadow);
    float3 finalRgb = lerp(float3(0.0, 0.0, 0.0), litGlass, inside);

    // Output premultiplied alpha for DirectComposition
    return float4(finalRgb * finalAlpha, finalAlpha);
}
