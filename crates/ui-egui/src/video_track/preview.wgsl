// Integer Y'CbCr conversion for SoundCraft's planar preview. Each component is
// exactly the same fixed-point operation as the reference Rust path.
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> rgba: array<u32>;
@group(0) @binding(2) var<storage, read> p: array<u32>;

fn sample(base: u32, count: u32, at: u32, fallback: i32) -> i32 {
    if (at >= count) {
        return fallback;
    }
    let addr = base + at;
    return i32((src[addr >> 2u] >> ((addr & 3u) * 8u)) & 255u);
}

fn component(value: i32) -> u32 {
    return u32(clamp(value >> 16u, 0, 255));
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) global: vec3<u32>) {
    let out_width = p[0u];
    if (global.x >= out_width || global.y >= p[1u]) {
        return;
    }
    let step = p[2u];
    let y_idx = global.y * step * p[3u] + global.x * step;
    let uv_idx = (global.y * step / p[6u]) * p[4u] + global.x * step / p[5u];
    let y = sample(0u, p[7u], y_idx, 16);
    var cb = sample(p[7u], p[8u], uv_idx, 128) - 128;
    var cr = sample(p[7u] + p[8u], p[9u], uv_idx, 128) - 128;
    var luma = y << 16u;
    if (p[14u] == 0u) {
        luma = (y - 16) * 76309;
        cb = (cb * 74606) >> 16u;
        cr = (cr * 74606) >> 16u;
    }
    luma += 32768;
    let r = component(luma + bitcast<i32>(p[10u]) * cr);
    let g = component(luma - bitcast<i32>(p[11u]) * cb - bitcast<i32>(p[12u]) * cr);
    let b = component(luma + bitcast<i32>(p[13u]) * cb);
    rgba[global.y * out_width + global.x] = r | (g << 8u) | (b << 16u) | 0xff000000u;
}
