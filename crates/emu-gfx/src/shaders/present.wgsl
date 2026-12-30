struct Params {
    scale_x: f32,
    scale_y: f32,
    is_bgra: f32,
    _pad: f32,
}

@group(0) @binding(0)
var frame_tex: texture_2d<f32>;

@group(0) @binding(1)
var frame_sampler: sampler;

@group(0) @binding(2)
var<uniform> params: Params;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0),
    );
    let p = positions[idx];
    var out: VertexOut;
    out.pos = vec4<f32>(p.x * params.scale_x, p.y * params.scale_y, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSample(frame_tex, frame_sampler, in.uv);
    if (params.is_bgra > 0.5) {
        return vec4<f32>(color.b, color.g, color.r, 1.0);
    }
    return vec4<f32>(color.rgb, 1.0);
}
