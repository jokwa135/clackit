// hyperglass.hlsl - Liquid HyperGlass shader for CLACKit
// Optical refraction (IOR 1.5), Jimenez 13-tap mip frost, chromatic dispersion,
// and an adaptive specular rim.

cbuffer GlassCB : register(b0)
{
    float4 uWin;     // xy: window size px, zw: region texture size px
    float4 uReg;     // xy: crop origin in desktop px, zw: desktop texture size px
    float4 uShape;   // xy: half-size CSS px, z: corner radius CSS px, w: dpi scale
    float4 uOptics;  // x: depth, y: bezel ratio, z: max bezel CSS px, w: zoom
    float4 uFrost;   // x: dispersion, y: blur sigma CSS px, z: saturation, w: luminance
    float4 uRim;     // x: contrast, y: rim gain, z: rim width CSS px, w: inner shade
    float4 uTint;    // rgb: tint color, a: tint alpha
    float4 uPass;    // xy: src texel size (down pass), zw: output size px (down pass)
};

static const float IOR = 1.5;
static const float3 LUMA_W = float3(0.2126, 0.7152, 0.0722);
static const float MAX_LOD = 7.0;
static const float LIGHT_ANGLE_DEG = -135.0;

Texture2D<float4> tSrc : register(t0);
SamplerState sLin : register(s0);

struct VSOut
{
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VSOut VSFull(uint id : SV_VertexID)
{
    VSOut o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.uv = uv;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float4 PSCrop(VSOut i) : SV_Target
{
    float2 px = uReg.xy + i.uv * uWin.zw;
    float2 uv = clamp(px / max(uReg.zw, 1.0), 0.0, 1.0);
    return float4(tSrc.SampleLevel(sLin, uv, 0).rgb, 1.0);
}

// 13-tap Jimenez downsample for smooth Gaussian-equivalent frost pyramid
float4 PSDown(VSOut i) : SV_Target
{
    float2 d = uPass.xy;
    float2 uv = i.uv;

    float3 a = tSrc.SampleLevel(sLin, uv + float2(-2.0, -2.0) * d, 0).rgb;
    float3 b = tSrc.SampleLevel(sLin, uv + float2( 0.0, -2.0) * d, 0).rgb;
    float3 c = tSrc.SampleLevel(sLin, uv + float2( 2.0, -2.0) * d, 0).rgb;
    float3 e = tSrc.SampleLevel(sLin, uv + float2(-1.0, -1.0) * d, 0).rgb;
    float3 f = tSrc.SampleLevel(sLin, uv + float2( 1.0, -1.0) * d, 0).rgb;
    float3 g = tSrc.SampleLevel(sLin, uv + float2(-2.0,  0.0) * d, 0).rgb;
    float3 h = tSrc.SampleLevel(sLin, uv, 0).rgb;
    float3 k = tSrc.SampleLevel(sLin, uv + float2( 2.0,  0.0) * d, 0).rgb;
    float3 l = tSrc.SampleLevel(sLin, uv + float2(-1.0,  1.0) * d, 0).rgb;
    float3 m = tSrc.SampleLevel(sLin, uv + float2( 1.0,  1.0) * d, 0).rgb;
    float3 n = tSrc.SampleLevel(sLin, uv + float2(-2.0,  2.0) * d, 0).rgb;
    float3 o = tSrc.SampleLevel(sLin, uv + float2( 0.0,  2.0) * d, 0).rgb;
    float3 p = tSrc.SampleLevel(sLin, uv + float2( 2.0,  2.0) * d, 0).rgb;

    float3 sum = h * 0.125;
    sum += (e + f + l + m) * 0.125;
    sum += (b + g + k + o) * 0.0625;
    sum += (a + c + n + p) * 0.03125;
    return float4(saturate(sum), 1.0);
}

float sdRoundBox(float2 p, float2 b, float r)
{
    float2 q = abs(p) - (b - r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float2 sdRoundBoxGrad(float2 p, float2 b, float r)
{
    const float eps = 0.5;
    float dx = sdRoundBox(p + float2(eps, 0.0), b, r) - sdRoundBox(p - float2(eps, 0.0), b, r);
    float dy = sdRoundBox(p + float2(0.0, eps), b, r) - sdRoundBox(p - float2(0.0, eps), b, r);
    float2 g = float2(dx, dy);
    float len = length(g);
    return (len > 1e-4) ? (g / len) : float2(0.0, 1.0);
}

float3 sampleFrost(float2 px, float lod)
{
    float2 uv = clamp(px / max(uWin.zw, 1.0), 0.0, 1.0);
    return tSrc.SampleLevel(sLin, uv, clamp(lod, 0.0, MAX_LOD)).rgb;
}

float4 PSGlass(VSOut i) : SV_Target
{
    if (uShape.x <= 1.0 || uShape.y <= 1.0)
        return float4(0.0, 0.0, 0.0, 0.0);

    float s = max(uShape.w, 0.5);
    float2 winPx = i.pos.xy;
    float2 centerPx = uWin.xy * 0.5;
    float2 pCss = (winPx - centerPx) / s;

    float radius = min(uShape.z, min(uShape.x, uShape.y));
    float dist = sdRoundBox(pCss, uShape.xy, radius);

    // Anti-aliased coverage mask
    float aa = 0.75 / s;
    float inside = 1.0 - smoothstep(-aa, aa, dist);

    if (inside <= 0.001)
        return float4(0.0, 0.0, 0.0, 0.0);

    // Bezel refraction profile (squircle-like optical thickness along rim)
    float shortSide = min(uShape.x, uShape.y) * 2.0;
    float bezel = min(shortSide * uOptics.y, uOptics.z);
    bezel = max(bezel, 1.0);
    float depthIn = max(-dist, 0.0);
    float t = saturate(depthIn / bezel);

    // Smooth dome slope near edge, flat in center
    float slope = (1.0 - t);
    slope = slope * slope * (3.0 - 2.0 * slope);
    float2 normal2 = sdRoundBoxGrad(pCss, uShape.xy, radius);

    // Snell-inspired displacement in CSS px
    float bendStrength = uOptics.x * (IOR - 1.0) * 18.0;
    float2 dispCss = -normal2 * (slope * bendStrength);

    // Subtle center lens zoom
    float zoom = max(uOptics.w, 0.5);
    float2 zoomedCss = pCss / zoom;
    float2 sampleBasePx = centerPx + (zoomedCss + dispCss) * s;

    // Frost mip level: slightly clearer right at the specular rim for crisp liquid refraction
    float sigmaDev = uFrost.y * s * lerp(0.55, 1.0, smoothstep(0.0, 1.0, t));
    float lod = (sigmaDev > 0.15) ? log2(max(1.0, 1.2 * sigmaDev)) : 0.0;

    // Chromatic dispersion along the rim
    float disp = uFrost.x * slope * 2.4 * s;
    float3 col;
    if (disp > 0.15)
    {
        col.r = sampleFrost(sampleBasePx + normal2 * disp, lod).r;
        col.g = sampleFrost(sampleBasePx, lod).g;
        col.b = sampleFrost(sampleBasePx - normal2 * disp, lod).b;
    }
    else
    {
        col = sampleFrost(sampleBasePx, lod);
    }

    // Color grading: saturation, contrast, luminance
    float luma = dot(col, LUMA_W);
    col = lerp(float3(luma, luma, luma), col, uFrost.z);
    col = (col - 0.5) * uRim.x + 0.5;
    col = saturate(col * uFrost.w);

    // Tint wash
    col = lerp(col, uTint.rgb, saturate(uTint.a));

    // Directional specular rim highlight + subtle inner dark line
    float angleRad = radians(LIGHT_ANGLE_DEG);
    float2 lightDir = float2(cos(angleRad), sin(angleRad));
    float rimWidth = max(uRim.z, 0.6);
    float rimBand = exp(-pow(depthIn / rimWidth, 2.0));
    float specAlign = saturate(dot(-normal2, lightDir) * 0.5 + 0.5);
    float rimLight = rimBand * (0.35 + 0.65 * pow(specAlign, 2.2)) * uRim.y;

    // Bottom edge subtle reflection + inner hairline shade
    float innerShade = exp(-pow(max(depthIn - rimWidth * 0.9, 0.0) / max(rimWidth * 1.4, 1.0), 2.0)) * uRim.w;
    col = saturate(col + rimLight - innerShade * 0.35);

    return float4(col * inside, inside);
}
