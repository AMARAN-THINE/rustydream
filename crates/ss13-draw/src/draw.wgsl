struct Screen { size: vec2<f32>, pad: vec2<f32> }
@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var atlas: texture_2d_array<f32>;

struct Out {
  @builtin(position) pos: vec4<f32>,
  @location(0) @interpolate(flat) at: vec2<i32>,
  @location(1) @interpolate(flat) from_: vec4<i32>,
}

// One rectangle for each picture. `from_`: place in the atlas, layer, and 0 if one pixel fills it all.
@vertex fn place(@builtin(vertex_index) n: u32, @location(0) box: vec4<i32>, @location(1) from_: vec4<i32>) -> Out {
  let corner = vec2<f32>(f32(n & 1u), f32(n >> 1u));
  let p = (vec2<f32>(box.xy) + corner * vec2<f32>(box.zw)) / screen.size;
  var o: Out;
  o.pos = vec4<f32>(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
  o.at = box.xy;
  o.from_ = from_;
  return o;
}

@fragment fn paint(o: Out) -> @location(0) vec4<f32> {
  let p = (vec2<i32>(floor(o.pos.xy)) - o.at) * o.from_.w;
  return textureLoad(atlas, o.from_.xy + p, o.from_.z, 0);
}
