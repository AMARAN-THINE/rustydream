// The same as scale.wgsl where the picture is shown larger than it is: what a pixel covers is then never more than two by two, and
// one smooth look between them, at the right place, gives just their shares.
struct Sizes { from_: vec2<f32>, to: vec2<f32> }
@group(0) @binding(0) var<uniform> s: Sizes;
@group(0) @binding(1) var t: texture_2d<f32>;
@group(0) @binding(2) var smoothly: sampler;

@fragment fn larger(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let one = s.from_ / s.to;
  let p = pos.xy * one;
  let edge = round(p);
  return textureSampleLevel(t, smoothly, (edge + clamp((p - edge) / one, vec2<f32>(-0.5), vec2<f32>(0.5))) / s.from_, 0.0);
}
