struct Burn { time: f32, intensity: f32, width: f32, height: f32 }
@group(0) @binding(0) var<uniform> burn: Burn;
struct Vertex { @builtin(position) position: vec4f, @location(0) uv: vec2f }
@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let points = array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
    var out: Vertex;
    out.position = vec4f(points[index], 0., 1.);
    out.uv = points[index] * vec2f(.5, -.5) + .5;
    return out;
}
fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1,311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
    let i = floor(p); let f = fract(p); let u = f*f*(3.-2.*f);
    return mix(mix(hash(i),hash(i+vec2f(1.,0.)),u.x),mix(hash(i+vec2f(0.,1.)),hash(i+1.),u.x),u.y);
}
fn fbm(p: vec2f) -> f32 { return noise(p)*.55+noise(p*2.1)*.28+noise(p*4.2)*.14; }
@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let uv = in.uv;
    let height = 1.-uv.y;
    let flow = fbm(vec2f(uv.x*6.,height*4.+burn.time*1.3));
    let sway = sin(height*6.-burn.time*2.)*.06*height;
    let width = abs(uv.x-.5+sway)*2.;
    let envelope = (1.-width*width)*(.28+.65*burn.intensity) - height;
    let fuel = envelope + (flow-.5)*.55;
    let body = smoothstep(-.05,.11,fuel);
    let hot = smoothstep(.12,.7,fuel);
    let core = mix(vec3f(.92,.12,.018),vec3f(1.,.69,.17),hot);
    let color = mix(core,vec3f(1.,.94,.71),smoothstep(.45,.85,fuel));
    let fade = smoothstep(0.,.1,uv.x)*smoothstep(0.,.1,1.-uv.x)*smoothstep(0.,.08,uv.y);
    return vec4f(color, body*fade*min(burn.intensity*5.,1.));
}
