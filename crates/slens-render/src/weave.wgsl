// The phase here must stay in step with weave.rs, which tests it.

struct Params {
  eye: vec3f,         // pixels
  pitch: f32,
  slant: f32,
  spacing: f32,       // pixels
  index: f32,
  offset: f32,        // cycles, user adjustment
  pattern: u32,
  swap: u32,
  pixel_cm: f32,
  cell: u32,          // which vernier strip to show
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var phase_map: texture_2d<f32>;
@group(0) @binding(2) var angle_map: texture_2d<f32>;
@group(0) @binding(3) var linear: sampler;

const PANEL = vec2f(3840.0, 2160.0);
const FILTER_SLOPE = 10.0;
// The phase that a viewer at exactly `eye` sees; the views change over there and half a
// cycle away. Measured on a PSV27-2 with the vernier: -0.22, see docs/hardware-notes.md.
// -0.25 is the round value it is taken to be.
const BETWEEN_EYES = -0.25;
const CROSSTALK = 0.0128535 / (1.0 - 0.0128535);

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1), 0.0, 1.0);
}

// Cycles for red, green, blue.
fn phase(frag: vec2f) -> vec3f {
  let c = frag - 0.5 - PANEL / 2.0;
  let d = vec2f(p.eye.x, -p.eye.y) - c;
  let ez = p.eye.z;
  let q = 1.0 - p.spacing / (ez * p.index);
  let u = d.x + p.slant * d.y;
  let k = q / (p.index * ez);
  let bend = sqrt(1.0 + dot(d, d) * (p.index * p.index - 1.0) * k * k);
  let shift = 3.0 * p.spacing * q * u / (p.pitch * p.index * ez * bend);
  let under_lens = (3.0 * (c.x + p.slant * c.y) + vec3f(0.0, 1.0, 2.0)) / p.pitch;
  let uv = frag / PANEL;
  let a = textureSampleLevel(phase_map, linear, uv, 0.0).r;
  let b = textureSampleLevel(angle_map, linear, uv, 0.0).r;
  return under_lens + shift - 2.0 * (u / ez) * (b - 0.5) + a + p.offset;
}

// A flat checkerboard at screen depth, with a ring in front of it and a disc behind it.
// `side` is -1 for the left eye and 1 for the right.
fn scene(frag: vec2f, side: f32) -> vec3f {
  let c = frag - PANEL / 2.0;
  let cell = vec2i(floor(c / 120.0));
  var col = mix(vec3f(0.16, 0.18, 0.24), vec3f(0.24, 0.27, 0.35), f32((cell.x + cell.y) & 1));
  let px = 1.0 / p.pixel_cm;
  // Nearer than the screen: the left eye's image is shifted right.
  let far = length(c - vec2f(750.0 + side * 0.25 * px, 0.0));
  if (far < 330.0) { col = vec3f(0.25, 0.6, 0.95) * (1.0 - 0.4 * far / 330.0); }
  let near = length(c - vec2f(-750.0 - side * 0.25 * px, 0.0));
  if (near < 330.0 && near > 200.0) { col = vec3f(1.0, 0.65, 0.2); }
  return col;
}

// A strip with a phase ramp of one cycle. Seen from exactly `eye`, with a perfect model, the
// bright bar is in the middle; anywhere else, its distance from there is the phase error.
// Geometry shared with output.rs.
fn vernier(frag: vec2f) -> vec3f {
  let centre = vec2f(384.0 + 768.0 * f32(p.cell % 5u), 360.0 + 720.0 * f32(p.cell / 5u));
  let d = frag - centre;
  if (abs(d.x) > 366.0 || abs(d.y) > 66.0) { return vec3f(0.0); }
  if (abs(d.x) > 360.0 || abs(d.y) > 60.0) { return vec3f(0.5); }
  let ph = fract(phase(frag) - BETWEEN_EYES + d.x / 720.0 + 0.5);
  return step(abs(ph - 0.5), vec3f(0.05));
}

@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  if (p.pattern == 4u) { return vec4f(vernier(pos.xy), 1.0); }
  var left: vec3f;
  var right: vec3f;
  switch p.pattern {
    case 0u: { left = vec3f(1.0, 0.0, 0.0); right = vec3f(0.0, 0.0, 1.0); }
    case 1u: { left = vec3f(1.0); right = vec3f(0.0); }
    default: { left = scene(pos.xy, -1.0); right = scene(pos.xy, 1.0); }
  }
  let ph = phase(pos.xy);
  if (p.pattern == 3u) {
    // A narrow slice of each cycle, for photographing the phase through the lens.
    return vec4f(step(abs(fract(ph) - 0.5), vec3f(0.1)), 1.0);
  }
  if (p.swap == 1u) { let t = left; left = right; right = t; }
  // Cancel the known leak between the views.
  let diff = right - left;
  let l = left - CROSSTALK * diff;
  let r = right + CROSSTALK * diff;
  let t = abs(2.0 * fract(ph - BETWEEN_EYES - 0.25) - 1.0);
  let w = clamp(-t * FILTER_SLOPE + FILTER_SLOPE * 0.5 + 0.5, vec3f(0.0), vec3f(1.0));
  return vec4f(mix(l, r, w), 1.0);
}

// Raw phase, for the test against weave.rs.
@fragment fn fs_phase(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return vec4f(phase(pos.xy), 1.0);
}
