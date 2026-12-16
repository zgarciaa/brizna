// A single instanced pipeline: each instance is a rectangle in px.
//   kind 0 = solid rect (backgrounds, cursor, underlines)
//   kind 1 = glyph (alpha mask from the R8 atlas, with the contrast boost)
//   kind 2 = sprite (alpha mask from the atlas, exact coverage)
//   kind 3 = rounded rect from an SDF: uv = (radius, border width),
//            color2 = border color
//   kind 4 = segment (capsule): uv = (half width, diagonal), its endpoints
//            are the quad's opposite corners inset by half width + 1 px:
//            diagonal 0 = top-left to bottom-right, 1 = bottom-left to
//            top-right
//   kind 5 = color glyph (premultiplied RGBA from the color atlas), its own
//            colors with the alpha of color (the cell's opacity)
// Compiled with fxc in build.rs (4_0 profiles -> runs on feature level 10_0+).

cbuffer Globals : register(b0) {
    float2 viewport;      // backbuffer size in px
    float2 atlas_size;    // atlas size in px
    float  text_contrast; // text contrast boost (0 = linear)
    float3 _pad;
};

Texture2D<float> atlas : register(t0);
Texture2D<float4> color_atlas : register(t1);

struct VSIn {
    float2 pos    : POS;    // top-left corner (px)
    float2 size   : SIZE;   // px
    float2 uv     : UV;     // atlas corner (px), or the SDF parameters
    float4 color  : COLOR0; // straight (non-premultiplied) RGBA
    float4 color2 : COLOR1; // border color of a rounded rect
    uint   kind   : KIND;
    uint   vid    : SV_VertexID;
};

struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
    // Position inside the quad (px), for the SDF kinds.
    float2 local : TEXCOORD1;
    // SDF parameters (uv) and the quad's size.
    nointerpolation float4 params : TEXCOORD2;
    nointerpolation float4 color  : COLOR0;
    nointerpolation float4 color2 : COLOR1;
    nointerpolation uint kind : KIND;
};

VSOut vs_main(VSIn i) {
    float2 corner = float2(i.vid & 1, i.vid >> 1);
    float2 p = i.pos + corner * i.size;
    VSOut o;
    o.pos = float4(p.x / viewport.x * 2.0 - 1.0, 1.0 - p.y / viewport.y * 2.0, 0.0, 1.0);
    o.uv = i.uv + corner * i.size;
    o.local = corner * i.size;
    o.params = float4(i.uv, i.size);
    o.color = i.color;
    o.color2 = i.color2;
    o.kind = i.kind;
    return o;
}

float4 premul(float4 c, float coverage) {
    float a = c.a * coverage;
    return float4(c.rgb * a, a);
}

float4 ps_main(VSOut i) : SV_Target {
    if (i.kind == 3) {
        // Rounded box distance at the pixel center: a whole-pixel straight
        // edge is fully covered, curves get 1 px of anti-aliasing.
        float2 half_size = i.params.zw * 0.5;
        float r = min(i.params.x, min(half_size.x, half_size.y));
        float2 q = abs(i.local - half_size) - half_size + r;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
        float outer = saturate(0.5 - d);
        float inner = saturate(0.5 - (d + i.params.y));
        // Fill and border don't overlap: add them.
        return premul(i.color, inner) + premul(i.color2, outer - inner);
    }
    if (i.kind == 4) {
        float hw = i.params.x;
        float m = hw + 1.0;
        float2 size = i.params.zw;
        float2 a = i.params.y < 0.5 ? float2(m, m) : float2(m, size.y - m);
        float2 b = i.params.y < 0.5 ? size - m : float2(size.x - m, m);
        float2 pa = i.local - a;
        float2 ba = b - a;
        float t = saturate(dot(pa, ba) / max(dot(ba, ba), 1e-6));
        float dist = length(pa - ba * t);
        return premul(i.color, saturate(0.5 - (dist - hw)));
    }
    if (i.kind == 5) {
        return color_atlas.Load(int3(floor(i.uv), 0)) * i.color.a;
    }
    float a = i.color.a;
    if (i.kind != 0) {
        float m = atlas.Load(int3(floor(i.uv), 0));
        if (i.kind == 1) {
            // DirectWrite-style contrast boost: slightly thickens thin
            // strokes. Light text on a dark background needs more of it
            // (set per theme). Sprites skip it: shades and anti-aliased
            // edges keep their exact coverage.
            float k = text_contrast;
            m = m * (k + 1.0) / (m * k + 1.0);
        }
        a *= m;
    }
    // Premultiplied output (blend ONE / INV_SRC_ALPHA).
    return float4(i.color.rgb * a, a);
}
