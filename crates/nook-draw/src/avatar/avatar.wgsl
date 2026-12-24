// Natasha：GPU 蒙皮＋簡化版 MToon（亮面／暗面兩段＋環境光）＋外框（反轉外殼）。
// 輸出是「預乘 alpha」：透明底，半透明的材質（眼睛高光、眉毛）疊上去時顏色已經乘過 alpha。

struct Globals {
    view_proj: mat4x4<f32>,
    // xyz＝往光源的方向（模型座標，已正規化）
    light: vec4<f32>,
};

struct Mat {
    base: vec4<f32>,
    // rgb＝暗面顏色；a＝alpha 門檻（MASK；其他是 0）
    shade: vec4<f32>,
    // x＝shadingShift y＝shadingToony z＝外框寬（公尺） w＝黑色補灰（道具）
    params: vec4<f32>,
    outline: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var<storage, read> joints: array<mat4x4<f32>>;
@group(2) @binding(0) var<uniform> m: Mat;
@group(2) @binding(1) var tex: texture_2d<f32>;
@group(2) @binding(2) var samp: sampler;
@group(2) @binding(3) var shade_tex: texture_2d<f32>;

struct In {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) j: vec4<u32>,
    @location(4) w: vec4<f32>,
};

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

fn skin(v: In) -> mat4x4<f32> {
    return joints[v.j.x] * v.w.x + joints[v.j.y] * v.w.y + joints[v.j.z] * v.w.z + joints[v.j.w] * v.w.w;
}

@vertex
fn vs_main(v: In) -> Out {
    let s = skin(v);
    var o: Out;
    o.clip = g.view_proj * (s * vec4<f32>(v.pos, 1.0));
    o.normal = normalize((s * vec4<f32>(v.normal, 0.0)).xyz);
    o.uv = v.uv;
    return o;
}

// 外框：頂點沿法線往外推，只畫背面（pipeline 剔掉正面）
@vertex
fn vs_outline(v: In) -> Out {
    let s = skin(v);
    let n = normalize((s * vec4<f32>(v.normal, 0.0)).xyz);
    var o: Out;
    o.clip = g.view_proj * vec4<f32>((s * vec4<f32>(v.pos, 1.0)).xyz + n * m.params.z, 1.0);
    o.normal = n;
    o.uv = v.uv;
    return o;
}

fn base_color(uv: vec2<f32>) -> vec4<f32> {
    let c = textureSample(tex, samp, uv) * m.base;
    if (c.a < m.shade.a) {
        discard;
    }
    return c;
}

@fragment
fn fs_main(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let lit = base_color(o.uv);
    // 雙面的材質（裙子內側）從背面看時法線要翻過來
    let n = select(-o.normal, o.normal, front);
    // MToon 1.0：shading = linearstep(-1+toony, 1-toony, N·L + shift)
    let toony = m.params.y;
    let s = clamp((dot(n, g.light.xyz) + m.params.x - (-1.0 + toony)) / max(2.0 - 2.0 * toony, 1e-4), 0.0, 1.0);
    // MToon 1.0：暗面顏色 = shadeColorFactor × shadeMultiplyTexture（沒有貼圖是白）
    let shade = textureSample(shade_tex, samp, o.uv).rgb * m.shade.rgb;
    // 兩項加起來是 1：亮面就是貼圖的顏色，不過曝
    var rgb = min(mix(shade, lit.rgb, s) * 0.85 + lit.rgb * 0.15, vec3<f32>(1.0));
    // 黑鐵鍋這種幾乎全黑的道具看不出形狀：只在黑的地方照受光角度補灰，再加一圈亮邊（鏡頭沿 -z 看）
    let dark = clamp(1.0 - dot(lit.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) / 0.08, 0.0, 1.0) * m.params.w;
    let edge = 1.0 - min(abs(n.z), 1.0);
    rgb += vec3<f32>(0.008 + 0.04 * max(dot(n, g.light.xyz), 0.0) + 0.09 * edge * edge * edge) * dark;
    let a = select(1.0, lit.a, m.shade.a < 0.0);
    return vec4<f32>(rgb * a, a);
}

@fragment
fn fs_outline(o: Out) -> @location(0) vec4<f32> {
    let c = base_color(o.uv);
    return vec4<f32>(m.outline.rgb * c.rgb, 1.0);
}
