// For small chips. The same shadows as in plane.wgsl, but blurred at half the size with the chip's own smoothing between pixels: a tenth of the work.
struct Quick {
  color: vec4<f32>,
  at: vec2<f32>,
  grow: f32,
  count: u32,
  taps: array<vec4<f32>, 8>,   // how far, how much
}
@group(0) @binding(0) var<uniform> s: Quick;
@group(0) @binding(1) var t: texture_2d<f32>;
@group(0) @binding(2) var smoothly: sampler;
const MARGIN: f32 = 32.0;

fn see(p: vec2<f32>) -> vec4<f32> { return textureSampleLevel(t, smoothly, p / vec2<f32>(textureDimensions(t)), 0.0); }
fn alpha(p: vec2<f32>) -> f32 {
  let ok = all(p >= vec2<f32>(0.0)) && all(p <= vec2<f32>(textureDimensions(t)));
  return select(0.0, see(p).a, ok);
}
@fragment fn shrink(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let p = pos.xy * 2.0 - MARGIN - s.at;
  var a = alpha(p);
  if (s.grow != 0.0) {
    let around = alpha(p + vec2<f32>(-1.0, -1.0)) + alpha(p + vec2<f32>(1.0, -1.0)) + alpha(p + vec2<f32>(-1.0, 1.0)) + alpha(p + vec2<f32>(1.0, 1.0));
    a = a + (1.0 - a) * min(around * 2.25, 1.0);
  }
  return vec4<f32>(a * s.color.a);
}
fn blur(p: vec2<f32>, step: vec2<f32>) -> vec4<f32> {
  var v = see(p) * s.taps[0].y;
  for (var i = 1u; i < s.count; i++) {
    let d = step * s.taps[i].x;
    v += (see(p - d) + see(p + d)) * s.taps[i].y;
  }
  return v;
}
@fragment fn soft_down(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> { return blur(pos.xy, vec2<f32>(0.0, 1.0)); }
@fragment fn soft_along(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> { return blur(pos.xy, vec2<f32>(1.0, 0.0)); }
@fragment fn put(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let v = see((pos.xy + MARGIN) * 0.5).a;
  return vec4<f32>(s.color.rgb * s.color.a * v, v);
}
