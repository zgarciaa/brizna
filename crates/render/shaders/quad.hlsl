// A single instanced pipeline: each instance is a rectangle in px.
//   kind 0 = solid rect (backgrounds, cursor, underlines)
//   kind 1 = glyph (alpha mask from the R8 atlas, with the contrast boost)
//   kind 2 = sprite (alpha mask from the atlas, exact coverage)
// Compiled with fxc in build.rs (4_0 profiles -> runs on feature level 10_0+).

cbuffer Globals : register(b0) {
    float2 viewport;      // backbuffer size in px
    float2 atlas_size;    // atlas size in px
    float  text_contrast; // text contrast boost (0 = linear)
    float3 _pad;
};

Texture2D<float> atlas : register(t0);

struct VSIn {
    float2 pos   : POS;    // top-left corner (px)
    float2 size  : SIZE;   // px
    float2 uv    : UV;     // atlas corner (px)
    float4 color : COLOR;  // straight (non-premultiplied) RGBA
    uint   kind  : KIND;
    uint   vid   : SV_VertexID;
};

struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
    nointerpolation float4 color : COLOR0;
    nointerpolation uint kind : KIND;
};

VSOut vs_main(VSIn i) {
    float2 corner = float2(i.vid & 1, i.vid >> 1);
    float2 p = i.pos + corner * i.size;
    VSOut o;
    o.pos = float4(p.x / viewport.x * 2.0 - 1.0, 1.0 - p.y / viewport.y * 2.0, 0.0, 1.0);
    o.uv = i.uv + corner * i.size;
    o.color = i.color;
    o.kind = i.kind;
    return o;
}

float4 ps_main(VSOut i) : SV_Target {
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
