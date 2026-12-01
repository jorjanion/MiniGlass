// MiniGlass — Dual Kawase Blur HLSL Shader (Downsample & Upsample)
// Fast GPU multi-pass blur for 180Hz glass backdrops.

cbuffer KawaseParams : register(b0)
{
    float2 TexelSize; // 1.0 / TextureSize
    float  Offset;    // Blur kernel radius multiplier
    float  _Pad;
};

Texture2D    SourceTex   : register(t0);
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

float4 PSDownsample(VSOut input) : SV_TARGET
{
    float2 uv = input.UV;
    float2 halfpixel = TexelSize * 0.5;
    float2 o = halfpixel * (1.0 + Offset);

    float4 sum = SourceTex.Sample(LinearClamp, uv) * 4.0;
    sum += SourceTex.Sample(LinearClamp, uv - o);
    sum += SourceTex.Sample(LinearClamp, uv + o);
    sum += SourceTex.Sample(LinearClamp, uv + float2(o.x, -o.y));
    sum += SourceTex.Sample(LinearClamp, uv - float2(o.x, -o.y));

    return sum * 0.125;
}

float4 PSUpsample(VSOut input) : SV_TARGET
{
    float2 uv = input.UV;
    float2 halfpixel = TexelSize * 0.5;
    float2 o = halfpixel * (1.0 + Offset);

    float4 sum = 0.0;
    sum += SourceTex.Sample(LinearClamp, uv + float2(-o.x * 2.0, 0.0));
    sum += SourceTex.Sample(LinearClamp, uv + float2(-o.x, o.y)) * 2.0;
    sum += SourceTex.Sample(LinearClamp, uv + float2(0.0, o.y * 2.0));
    sum += SourceTex.Sample(LinearClamp, uv + float2(o.x, o.y)) * 2.0;
    sum += SourceTex.Sample(LinearClamp, uv + float2(o.x * 2.0, 0.0));
    sum += SourceTex.Sample(LinearClamp, uv + float2(o.x, -o.y)) * 2.0;
    sum += SourceTex.Sample(LinearClamp, uv + float2(0.0, -o.y * 2.0));
    sum += SourceTex.Sample(LinearClamp, uv + float2(-o.x, -o.y)) * 2.0;

    return sum / 12.0;
}
