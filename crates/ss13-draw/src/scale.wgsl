// The picture at the size it is shown: each pixel is the average of the part of the picture it covers. Larger, that gives hard-edged
// pixels that all look equally big; smaller, nothing is left out, so nothing shimmers while the picture scrolls.
struct Sizes { from_: vec2<f32>, to: vec2<f32> }
@group(0) @binding(0) var<uniform> s: Sizes;
@group(0) @binding(1) var t: texture_2d<f32>;

@fragment fn scale(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let one = s.from_ / s.to;
  let a = (pos.xy - 0.5) * one;
  let b = min(a + one, s.from_);
  let i = vec2<i32>(floor(a));
  let n = clamp(vec2<i32>(ceil(b)) - i, vec2<i32>(1), vec2<i32>(8));
  var sum = vec4<f32>(0.0);
  var all = 0.0;
  for (var y = 0; y < n.y; y++) {
    for (var x = 0; x < n.x; x++) {
      let p = i + vec2<i32>(x, y);
      let q = vec2<f32>(p);
      let part = max(min(b, q + 1.0) - max(a, q), vec2<f32>(0.0));
      let w = part.x * part.y;
      sum += textureLoad(t, min(p, vec2<i32>(s.from_) - 1), 0) * w;
      all += w;
    }
  }
  return sum / max(all, 1e-6);
}
