// Whole pictures: a plane put on another, and its shadow. The sums are those of PlaneShadow::cast, in whole numbers.
struct Shadow {
  color: vec4<u32>,   // r, g, b, alpha
  at: vec2<i32>,
  grow: u32,
  count: u32,
  weights: array<vec4<u32>, 16>,
}
@group(0) @binding(0) var<uniform> s: Shadow;
@group(0) @binding(1) var t: texture_2d<f32>;
const MARGIN: i32 = 32;

@vertex fn whole(@builtin(vertex_index) n: u32) -> @builtin(position) vec4<f32> {
  return vec4<f32>(f32((n << 1u) & 2u) * 2.0 - 1.0, 1.0 - f32(n & 2u) * 2.0, 0.0, 1.0);
}
@fragment fn copy(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  return textureLoad(t, vec2<i32>(floor(pos.xy)), 0);
}

fn part(v: u32) -> u32 { return (v + 128u + (v >> 8u)) >> 8u; }
fn weight(i: u32) -> u32 { return s.weights[i >> 2u][i & 3u]; }
fn times(v: u32, k: u32) -> u32 { return (v * k + 16384u) >> 15u; }
fn inside(p: vec2<i32>) -> bool { return all(p >= vec2<i32>(0)) && all(p < vec2<i32>(textureDimensions(t))); }
fn alpha(p: vec2<i32>) -> u32 {
  if (!inside(p)) { return 0u; }
  return u32(round(textureLoad(t, p, 0).a * 255.0));
}
// 16 bits in two channels: every chip can write those.
fn pack(v: u32) -> vec4<f32> { return vec4<f32>(f32(v >> 8u) / 255.0, f32(v & 255u) / 255.0, 0.0, 1.0); }
fn wide(p: vec2<i32>) -> u32 {
  if (!inside(p)) { return 0u; }
  let c = textureLoad(t, p, 0);
  return (u32(round(c.r * 255.0)) << 8u) + u32(round(c.g * 255.0));
}

@fragment fn grow(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let p = vec2<i32>(floor(pos.xy)) - vec2<i32>(MARGIN) - s.at;
  var a = alpha(p);
  if (s.grow != 0u) {
    let beside = alpha(p + vec2<i32>(-1, 0)) + alpha(p + vec2<i32>(1, 0)) + alpha(p + vec2<i32>(0, -1)) + alpha(p + vec2<i32>(0, 1));
    let corners = alpha(p + vec2<i32>(-1, -1)) + alpha(p + vec2<i32>(1, -1)) + alpha(p + vec2<i32>(-1, 1)) + alpha(p + vec2<i32>(1, 1));
    let sum = min((a * 21u + beside * 23u + corners * 8u) >> 4u, 255u);
    a = a + part((255u - a) * sum);
  }
  return pack(part(a * s.color.a) << 6u);
}
fn weigh(p: vec2<i32>, step: vec2<i32>) -> u32 {
  var v = times(wide(p), weight(0u));
  for (var i = 1u; i < s.count; i++) {
    v += times(wide(p - step * i32(i)) + wide(p + step * i32(i)), weight(i));
  }
  return v;
}
@fragment fn down(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  return pack(weigh(vec2<i32>(floor(pos.xy)), vec2<i32>(0, 1)));
}
@fragment fn along(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
  let v = min((weigh(vec2<i32>(floor(pos.xy)) + vec2<i32>(MARGIN), vec2<i32>(1, 0)) + 32u) >> 6u, 255u);
  let c = vec3<u32>(part(s.color.r * s.color.a), part(s.color.g * s.color.a), part(s.color.b * s.color.a));
  return vec4<f32>(f32(part(c.r * v)), f32(part(c.g * v)), f32(part(c.b * v)), f32(v)) / 255.0;
}
