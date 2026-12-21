// MiniGlass - Real-time Procedural Live Wallpaper HLSL Shaders
// Mode 1: LiquidCaustics - Refractive liquid glass caustics with cursor ripple
// Mode 2: AuroraDrift    - Drifting aurora borealis curtains with subtle starfield
// Mode 3: WeatherSky     - Reactive sky driven by live WeatherCondition and day/night

cbuffer LiveWallpaperParams : register(b0)
{
    float2 Resolution;
    float2 CursorUV;     // Normalized cursor position on monitor (0..1)
    float  Time;
    uint   Mode;         // 1=LiquidCaustics, 2=AuroraDrift, 3=WeatherSky
    float  Aspect;       // width / height
    float  OledCap;      // Luminance cap (1.0 normal, ~0.42 OLED Pure)
    float4 AccentColor;  // Adaptive or manual accent RGBA
    uint   WeatherCode;  // 0=Clear,1=PartlyCloudy,2=Cloudy,3=Fog,4=Drizzle,5=Rain,6=Snow,7=Storm
    float  IsDay;        // 1.0 = day, 0.0 = night
    float  DitherAmp;    // OLED anti-banding dither (1/255)
    float  _Pad;
};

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
    float2x2 rot = float2x2(0.80, -0.60, 0.60, 0.80);
    for (int i = 0; i < 4; ++i)
    {
        v += amp * noise2(p);
        p = mul(rot, p) * 2.02 + float2(13.1, 7.7);
        amp *= 0.5;
    }
    return v;
}

float3 render_liquid_caustics(float2 uv, float2 p, float2 cursorP, float t, float3 accent)
{
    // Subtle cursor-driven fluid ripple
    float2 cd = p - cursorP;
    float cdist = length(cd);
    float ripple = sin(cdist * 14.0 - t * 2.8) * exp(-cdist * 3.8) * 0.045;
    float2 q = p + normalize(cd + float2(1e-4, 1e-4)) * ripple;

    // Multi-layered interference caustics
    float2 uv1 = q * 2.6 + float2(t * 0.14, -t * 0.09);
    float2 uv2 = q * 3.4 + float2(-t * 0.11, t * 0.13);
    float n1 = fbm(uv1 + float2(fbm(uv2), fbm(uv1 + 4.2)));
    float n2 = fbm(uv2 * 1.15 - float2(n1 * 1.3, t * 0.08));

    float ridge1 = 1.0 - abs(n1 * 2.0 - 1.0);
    float ridge2 = 1.0 - abs(n2 * 2.0 - 1.0);
    float caustic = pow(saturate(ridge1 * 0.6 + ridge2 * 0.55), 3.4);
    float highlight = pow(saturate(ridge1 * ridge2 * 1.45), 5.0);

    // Deep liquid glass base gradient
    float3 deepBase = lerp(float3(0.02, 0.04, 0.08), accent * 0.18 + float3(0.02, 0.04, 0.07), 1.0 - uv.y * 0.75);
    float3 midGlow = lerp(accent, float3(0.35, 0.78, 0.98), 0.35);
    float3 specCol = lerp(midGlow, float3(0.92, 0.97, 1.0), 0.55);

    float cursorGlow = exp(-cdist * 3.2) * 0.14;
    float3 col = deepBase + midGlow * (caustic * 0.58 + cursorGlow) + specCol * (highlight * 0.48);

    // Soft vignette for visual depth
    float vig = 1.0 - 0.30 * dot(uv - 0.5, uv - 0.5) * 2.2;
    return col * saturate(vig);
}

float3 render_aurora_drift(float2 uv, float2 p, float2 cursorP, float t, float3 accent)
{
    // Night sky gradient with subtle cursor parallax
    float2 parallax = (cursorP - float2(0.5 * Aspect, 0.5)) * 0.04;
    float3 skyTop = float3(0.012, 0.020, 0.048);
    float3 skyBot = float3(0.032, 0.052, 0.095);
    float3 col = lerp(skyTop, skyBot, pow(saturate(uv.y), 1.35));

    // Subtle crisp starfield in upper sky
    float2 starCell = floor((uv + parallax * 0.25) * float2(140.0 * Aspect, 140.0));
    float sh = hash21(starCell);
    if (sh > 0.992)
    {
        float twinkle = 0.55 + 0.45 * sin(t * (1.5 + frac(sh * 91.0) * 2.5) + sh * 62.8);
        float horizonFade = smoothstep(0.82, 0.12, uv.y);
        col += float3(0.78, 0.88, 1.0) * (twinkle * horizonFade * 0.42);
    }

    // Three layered vertical aurora curtains
    float3 palA = lerp(float3(0.14, 0.88, 0.62), accent, 0.35);
    float3 palB = lerp(float3(0.24, 0.62, 0.96), accent, 0.55);
    float3 palC = lerp(float3(0.58, 0.30, 0.88), accent, 0.25);

    [unroll]
    for (int i = 0; i < 3; ++i)
    {
        float fi = (float)i;
        float speed = 0.16 + fi * 0.05;
        float xCoord = p.x * (1.25 + fi * 0.35) + parallax.x * (1.5 + fi) + t * speed * (i == 1 ? -0.7 : 1.0);
        float wave = sin(xCoord * 2.1 + fbm(float2(xCoord * 0.8, t * 0.08 + fi * 2.3)) * 3.4);
        float bandY = 0.30 + fi * 0.13 + wave * 0.11;
        float distY = uv.y - bandY;

        // Sharp lower edge, soft tall upward curtain rays
        float lowerMask = smoothstep(0.08, -0.02, distY);
        float upperMask = exp(-max(-distY, 0.0) * (4.2 + fi * 1.1));
        float rays = 0.55 + 0.45 * noise2(float2(xCoord * 8.5, uv.y * 2.5 - t * 0.25));
        float intensity = lowerMask * upperMask * rays * (0.48 - fi * 0.08);

        float3 ribbonCol = (i == 0) ? palA : ((i == 1) ? palB : palC);
        col += ribbonCol * intensity;
    }

    return col;
}

float3 render_weather_sky(float2 uv, float2 p, float2 cursorP, float t, float3 accent, uint code, float isDay)
{
    float dayMix = saturate(isDay);
    bool isOvercast = (code == 2 || code == 3 || code == 4 || code == 5 || code == 7);
    bool isStorm = (code == 7);
    bool isRain = (code == 4 || code == 5 || code == 7);
    bool isSnow = (code == 6);
    bool isFog = (code == 3);

    // Base sky palette for day vs night and clear vs overcast
    float3 dayTop = isStorm ? float3(0.08, 0.11, 0.16)
                  : (isOvercast ? float3(0.24, 0.30, 0.39) : float3(0.11, 0.32, 0.62));
    float3 dayBot = isStorm ? float3(0.16, 0.20, 0.27)
                  : (isOvercast ? float3(0.42, 0.48, 0.56) : float3(0.46, 0.68, 0.88));
    float3 nightTop = isStorm ? float3(0.02, 0.03, 0.05) : float3(0.015, 0.028, 0.068);
    float3 nightBot = isStorm ? float3(0.05, 0.07, 0.11) : float3(0.055, 0.095, 0.175);

    float3 topCol = lerp(nightTop, dayTop, dayMix);
    float3 botCol = lerp(nightBot, dayBot, dayMix);
    botCol = lerp(botCol, accent * (0.35 + 0.35 * dayMix), 0.14);
    float3 col = lerp(topCol, botCol, pow(saturate(uv.y), 1.1));

    // Sun or moon halo
    if (!isOvercast && !isFog)
    {
        float2 celPos = float2(Aspect * (0.76 + (cursorP.x / max(Aspect, 0.1) - 0.5) * 0.03), 0.24);
        float cdist = length(p - celPos);
        float3 celCol = lerp(float3(0.75, 0.84, 1.0), float3(1.0, 0.90, 0.72), dayMix);
        col += celCol * (exp(-cdist * 5.2) * 0.42 + exp(-cdist * 18.0) * 0.55);
    }

    // Night stars when clear or partly cloudy
    if (dayMix < 0.5 && (code == 0 || code == 1))
    {
        float2 starCell = floor(uv * float2(130.0 * Aspect, 130.0));
        float sh = hash21(starCell);
        if (sh > 0.993)
        {
            float tw = 0.5 + 0.5 * sin(t * 2.0 + sh * 45.0);
            col += float3(0.84, 0.90, 1.0) * (tw * (1.0 - dayMix) * smoothstep(0.75, 0.1, uv.y) * 0.45);
        }
    }

    // Procedural drifting clouds
    float cloudDensity = (code == 0) ? 0.15
                       : (code == 1) ? 0.42
                       : (isFog ? 0.72 : 0.68);
    float2 cloudUv = float2(p.x * 1.45 + t * 0.035, p.y * 2.2);
    float c1 = fbm(cloudUv);
    float c2 = fbm(cloudUv * 1.9 - float2(t * 0.02, 0.0));
    float cloud = smoothstep(0.78 - cloudDensity * 0.48, 0.88, c1 * 0.65 + c2 * 0.35);
    float3 cloudCol = isStorm ? float3(0.18, 0.22, 0.29)
                    : lerp(float3(0.14, 0.19, 0.28), float3(0.84, 0.89, 0.96), dayMix);
    col = lerp(col, cloudCol, cloud * (isFog ? 0.62 : 0.48));

    // Fog veil near horizon
    if (isFog)
    {
        float fogBand = smoothstep(0.25, 0.95, uv.y);
        float3 fogCol = lerp(float3(0.14, 0.17, 0.22), float3(0.68, 0.73, 0.79), dayMix);
        col = lerp(col, fogCol, fogBand * 0.42);
    }

    // Rain streaks
    if (isRain)
    {
        float2 rainP = float2(p.x * 26.0 + uv.y * 4.5, uv.y * 7.5 - t * 3.8);
        float2 cell = floor(rainP);
        float2 f = frac(rainP);
        float rh = hash21(cell);
        float drop = step(code == 4 ? 0.82 : 0.70, rh)
                   * smoothstep(0.14, 0.0, abs(f.x - 0.5))
                   * smoothstep(0.0, 0.35, f.y)
                   * smoothstep(1.0, 0.65, f.y);
        col += float3(0.65, 0.78, 0.92) * (drop * (0.14 + 0.10 * dayMix));
    }

    // Snow flakes
    if (isSnow)
    {
        float2 snowP = float2(p.x * 12.0 + sin(uv.y * 6.0 + t * 0.9) * 0.4, uv.y * 12.0 - t * 0.55);
        float2 cell = floor(snowP);
        float2 f = frac(snowP) - 0.5;
        float sh = hash21(cell);
        float flake = step(0.76, sh) * smoothstep(0.18, 0.03, length(f));
        col += float3(0.90, 0.95, 1.0) * (flake * 0.45);
    }

    // Distant thunderstorm sheet lightning pulse
    if (isStorm)
    {
        float cycle = frac(t * 0.13);
        float flash = exp(-pow((cycle - 0.82) * 38.0, 2.0)) + 0.55 * exp(-pow((cycle - 0.855) * 55.0, 2.0));
        float cloudMask = smoothstep(0.65, 0.15, uv.y) * (0.4 + 0.6 * c1);
        col += float3(0.62, 0.76, 1.0) * (flash * cloudMask * 0.38);
    }

    return col;
}

float4 PSMain(VSOut input) : SV_TARGET
{
    float2 uv = input.UV;
    float2 p = float2(uv.x * Aspect, uv.y);
    float2 cursorP = float2(saturate(CursorUV.x) * Aspect, saturate(CursorUV.y));
    float3 accent = saturate(AccentColor.rgb);

    float3 col;
    if (Mode == 0)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    else if (Mode == 1)
    {
        col = render_liquid_caustics(uv, p, cursorP, Time, accent);
    }
    else if (Mode == 2)
    {
        col = render_aurora_drift(uv, p, cursorP, Time, accent);
    }
    else if (Mode == 3)
    {
        col = render_weather_sky(uv, p, cursorP, Time, accent, WeatherCode, IsDay);
    }
    else
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    // OLED safety luminance cap: scale peak output and preserve true black floor
    float cap = saturate(OledCap);
    if (cap < 0.99)
    {
        col = max(col - 0.025, 0.0) * cap;
    }

    // Anti-banding dither (skip on pure black OLED pixels so pixels remain off)
    float luma = dot(col, float3(0.299, 0.587, 0.114));
    float ditherMask = (cap < 0.99) ? smoothstep(0.002, 0.015, luma) : 1.0;
    float dither = (hash21(uv * Resolution) - 0.5) * DitherAmp * ditherMask;

    return float4(saturate(col + dither), 1.0);
}
