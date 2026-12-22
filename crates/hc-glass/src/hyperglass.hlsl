// hyperglass.hlsl - Liquid HyperGlass shader for HyperIsle
// Optical refraction (IOR 1.5), Jimenez 13-tap mip frost, chromatic dispersion,
// adaptive specular rim, soft outer drop shadow, and seamless Notch <-> Floating morph.

cbuffer GlassCB : register(b0)
{
    float4 uWin;     // xy: window size px, zw: region texture size px
    float4 uReg;     // xy: crop origin in desktop px, zw: desktop texture size px
    float4 uShape;   // xy: half-size CSS px, z: corner radius CSS px, w: dpi scale
    float4 uOptics;  // x: depth, y: bezel ratio, z: max bezel CSS px, w: zoom
    float4 uFrost;   // x: dispersion, y: blur sigma CSS px, z: saturation, w: luminance
    float4 uRim;     // x: contrast, y: rim gain, z: rim width CSS px, w: inner shade
    float4 uShadow;  // x: light angle deg, y: shadow opacity, z: shadow offset Y CSS px, w: shadow spread CSS px
    float4 uTint;    // rgb: tint color, a: tint alpha
    float4 uSub;     // xy: shape center offset from window center (device px), z: notch_factor (0=floating, 1=notch), w: opacity
    float4 uPass;    // xy: src texel size (down pass), zw: output size px (down pass)
    float4 uGlow;    // rgb: silhouette glow color (0..1), w: enabled/strength (0=off, 1=on)
};

static const float IOR = 1.5;
static const float3 LUMA_W = float3(0.2126, 0.7152, 0.0722);
static const float MAX_LOD = 7.0;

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

// Clean rounded-box SDF with independent top vs bottom corner radii:
// - Floating (uSub.z = 0): full 360-degree liquid-glass capsule (rTop = rBottom).
// - Notch (uSub.z = 1): flush top edge (rTop = 0) with smooth rounded bottom corners, zero seams.
float sdIsland(float2 p, float2 b, float rBottom, float rTop)
{
    float r = (p.y < 0.0) ? rTop : rBottom;
    r = min(r, min(b.x, b.y));
    float2 q = abs(p) - (b - r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float2 sdIslandGrad(float2 p, float2 b, float rBottom, float rTop)
{
    const float eps = 0.5;
    float dx = sdIsland(p + float2(eps, 0.0), b, rBottom, rTop) - sdIsland(p - float2(eps, 0.0), b, rBottom, rTop);
    float dy = sdIsland(p + float2(0.0, eps), b, rBottom, rTop) - sdIsland(p - float2(0.0, eps), b, rBottom, rTop);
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
    if (uShape.x <= 1.0 || uShape.y <= 1.0 || uSub.w <= 0.001)
        return float4(0.0, 0.0, 0.0, 0.0);

    float s = max(uShape.w, 0.5);
    float2 winPx = i.pos.xy;
    float2 centerPx = uWin.xy * 0.5 + uSub.xy;
    float2 pCss = (winPx - centerPx) / s;

    float rBottom = min(uShape.z, min(uShape.x, uShape.y));
    float rTop = lerp(rBottom, 0.0, saturate(uSub.z));

    float dist = sdIsland(pCss, uShape.xy, rBottom, rTop);

    // Anti-aliased coverage mask
    float aa = 0.75 / s;
    float inside = 1.0 - smoothstep(-aa, aa, dist);

    // Soft outer drop shadow + optional colored silhouette halo outside the glass pill
    float shadowAlpha = 0.0;
    if (uShadow.y > 0.001 && dist > -aa)
    {
        float2 sp = pCss - float2(0.0, uShadow.z);
        float sdist = max(sdIsland(sp, uShape.xy, rBottom, rTop), 0.0);
        float spread = max(uShadow.w, 1.0);
        float falloff = exp(-(sdist * sdist) / (0.35 * spread * spread));
        shadowAlpha = uShadow.y * falloff * (1.0 - inside) * uSub.w;
    }

    // In Notch mode (uSub.z = 1), suppress glow & rim along the top edge so it stays flush with the screen bezel
    float distFromTop = pCss.y + uShape.y;
    float notchTopGlowMask = lerp(1.0, smoothstep(0.0, 12.0, distFromTop), saturate(uSub.z));
    float notchTopRimMask = lerp(1.0, smoothstep(0.0, 6.0, distFromTop), saturate(uSub.z));

    float outerGlowA = 0.0;
    if (uGlow.w > 0.001 && dist > -aa)
    {
        float gd = max(dist, 0.0);
        float halo = exp(-pow(gd / 7.5, 1.45));
        outerGlowA = halo * 0.58 * uGlow.w * notchTopGlowMask * (1.0 - inside) * uSub.w;
    }

    if (inside <= 0.001)
    {
        float outA = saturate(shadowAlpha + outerGlowA * (1.0 - shadowAlpha));
        float3 outRgb = uGlow.rgb * outerGlowA;
        return float4(outRgb, outA);
    }

    // Bezel refraction profile (squircle-like optical thickness along rim)
    float shortSide = min(uShape.x, uShape.y) * 2.0;
    float bezel = min(shortSide * uOptics.y, uOptics.z);
    bezel = max(bezel, 1.0);
    float depthIn = max(-dist, 0.0);
    float t = saturate(depthIn / bezel);

    // Smooth dome slope near edge, flat in center
    float slope = (1.0 - t);
    slope = slope * slope * (3.0 - 2.0 * slope);
    float2 normal2 = sdIslandGrad(pCss, uShape.xy, rBottom, rTop);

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
    float angleRad = radians(uShadow.x);
    float2 lightDir = float2(cos(angleRad), sin(angleRad));
    float rimWidth = max(uRim.z, 0.6);
    float rimBand = exp(-pow(depthIn / rimWidth, 2.0));
    float specAlign = saturate(dot(-normal2, lightDir) * 0.5 + 0.5);
    float rimLight = rimBand * (0.35 + 0.65 * pow(specAlign, 2.2)) * uRim.y * notchTopRimMask;

    // Bottom edge subtle reflection + inner hairline shade
    float innerShade = exp(-pow(max(depthIn - rimWidth * 0.9, 0.0) / max(rimWidth * 1.4, 1.0), 2.0)) * uRim.w * notchTopRimMask;
    col = saturate(col + rimLight - innerShade * 0.35);

    // Optional luminous colored silhouette rim hugging the exact SDF contour (masked on top edge in Notch mode)
    if (uGlow.w > 0.001)
    {
        float rimGlow = exp(-pow(depthIn / 2.2, 2.0)) * 0.85 * uGlow.w * notchTopGlowMask;
        float innerBounce = exp(-depthIn / 10.0) * 0.16 * uGlow.w * notchTopGlowMask;
        col = saturate(col + uGlow.rgb * (rimGlow + innerBounce));
    }

    // Premultiplied alpha composite with outer drop shadow + colored silhouette halo
    float a = inside * uSub.w;
    float3 premul = col * a + uGlow.rgb * outerGlowA * (1.0 - a);
    float outAlpha = saturate(a + max(shadowAlpha, outerGlowA) * (1.0 - a));
    return float4(premul, outAlpha);
}
