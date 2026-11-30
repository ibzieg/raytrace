# raytrace

A ray tracer with photon mapping, written in Rust. It is a port of a
2011 Java/Swing/JOGL course project (CSCD 570, Spring 2011).

![Photon mapped box room](docs/images/box_test_4_photons.png)

## Features

- Whitted-style ray tracing: Phong shading, hard/soft shadows, mirror
  reflection and refraction
- Point lights, glowing spheres and rectangular panels; area lights cast real
  soft shadows and show up in the image and in mirrors
- Photon mapping after Jensen: direct light from shadow rays, caustics from
  the caustic map, and indirect light from the indirect map or by final
  gathering over precomputed irradiance with an irradiance cache (kd-tree,
  k-nearest density estimates over a flattened disc). Photons carry physical
  power and follow one path each by Russian roulette on the material's
  reflectances. Caustic photons are aimed at glass and mirrors through
  projection maps. The 2011 direct-map shading is still available.
- Triangle meshes from Wavefront OBJ/MTL, accelerated by a binned-SAH BVH, plus
  analytic spheres
- N-rooks anti-aliasing; all cores via rayon; deterministic output
- Converter for the original XML `.scene` files

## Example scenes

All in `assets/scenes/`. `box_scene.toml` and the three listed under the table
were converted from the 2011 project.

| | |
|---|---|
| ![](docs/images/ripple_glass.png) `ripple_glass.toml`: a rippled glass pane bending the view behind it and casting caustics (photon mapped) | ![](docs/images/caustics.png) `caustics.toml`: glass focusing light (photon mapped) |
| ![](docs/images/monkeys.png) `monkeys.toml`: glass, chrome and plaster in the box room, lit by a ceiling panel (photon mapped) | ![](docs/images/teapot.png) `teapot.toml`: two colored lights, soft shadows |
| ![](docs/images/still_life.png) `still_life.toml`: scene materials on meshes without MTL files | ![](docs/images/mirrors.png) `mirrors.toml`: facing mirrors, 12 bounces |
| ![](docs/images/box_scene_whitted.png) `box_scene.toml`: the original 2011 scene | |

Also from 2011: `box_test_4.toml`, `reflect_ring.toml`, `box_parallelepiped.toml`.

### Animation

![Camera orbiting the rippled glass pane](docs/images/ripple_glass_orbit.gif)

`ripple_glass.toml` with the camera swinging 36° around the pane: the view
through the glass shifts while the caustics on the floor stay put. Made with:

```sh
./target/release/raytrace animate assets/scenes/ripple_glass.toml --height 480 \
    --frames 120 --orbit 36 -o renders/ripple_frames \
    --video renders/ripple_glass_orbit.mp4 --gif docs/images/ripple_glass_orbit.gif
```

## Usage

```sh
cargo build --release

# Whitted ray tracing
./target/release/raytrace render assets/scenes/box_scene.toml -o box.png

# Photon mapping
./target/release/raytrace render assets/scenes/box_test_4.toml -o box_pm.png \
    --photon-count 400000

# 4 s animation: the camera swings 36° around the scene's target, easing in
# and out (--turntable circles instead). Photon maps are built once and
# reused for every frame. --video and --gif need ffmpeg.
./target/release/raytrace animate assets/scenes/caustics.toml -o frames \
    --frames 120 --fps 30 --video caustics.mp4 --gif caustics.gif

# Convert an old XML scene
./target/release/raytrace convert legacy/scenes/box_scene.scene -o assets/scenes/box_scene.toml
```

### Viewer

```sh
cargo run --release -p raytrace-viewer -- assets/scenes/box_test_4.toml
```

An egui app with every render and photon setting. Photon maps are traced once
and reused until a photon setting changes, so the camera can move freely with
photon mapping on.

- **Camera:** drag to orbit, right-drag or shift-drag to pan, scroll to zoom.
  While you move, each frame is an interactive render: one sample per pixel,
  one shadow ray per light, and photon light read from estimates precomputed
  once per photon map (`lookup = "precomputed"`). The preview size adapts to
  keep frames near 50 ms. On an M1 Pro, the photon-mapped example scenes run
  at about 17–30 fps at full size; `ripple_glass` drops to half size.
- **Refining:** once you stop, 16 interactive passes at full size average into
  a clean image within about a second, then the full-quality render (density
  estimates, final gathering) fills in row by row.
- **Photon overlay:** draws the stored photons over the image (direct,
  indirect and caustic, each in its own color, with occluded ones hidden).
  Useful for tuning the gather radii.
- **Display:** exposure (EV) and gamma, applied at display time, so changing
  them doesn't re-render. Gamma 1.0 matches the original look.
- **Saving:** "Save PNG…" applies the display settings. "Save scene…" writes the
  current settings and camera back to TOML.

The CLI has the same display controls: `--exposure 0.5 --gamma 2.2` (or `--srgb` for the exact sRGB curve), and
`--interactive` renders exactly what the viewer shows while the camera moves.

Run `raytrace render --help` for all flags. Everything else (radii, exposure,
depth, background…) is set in the scene file.

## Scene format

TOML, world-space coordinates. Matrices are written as four rows.

```toml
[camera]
eye = [0.0, 0.0, 10.0]
target = [0.0, 0.0, 0.0]
up = [0.0, 1.0, 0.0]      # or: view_matrix = [[...], [...], [...], [...]]
near = 9.0                # image plane distance
far = 1000.0
window = { left = -5.47, right = 5.47, bottom = -5.0, top = 5.0 }  # on near plane

[[light]]                 # point light
position = [0.0, 6.74, -9.25]
diffuse = [0.5, 0.5, 0.5]
specular = [1.0, 1.0, 1.0]

[[light]]                 # glowing sphere
position = [1.0, 9.0, 1.0]
radius = 0.8

[[light]]                 # one-sided panel; width runs along X where it can
position = [0.0, 7.3, -9.0]
size = [4.0, 3.0]
normal = [0.0, -1.0, 0.0] # the way it faces (this is the default)

[[material]]              # optional; see below
name = "glass"
kd = [0.9, 0.9, 0.9]
transmissivity = 0.9      # also: ka, ks, shininess, reflectivity, ior

[[object]]
mesh = "../objects/sphere.obj"     # relative to the scene file
translate = [0.0, 1.0, 0.0]        # all placement is optional
rotate = [0.0, 45.0, 0.0]          # degrees about X, then Y, then Z
scale = 1.5                        # or [x, y, z]
material = "glass"                 # use this [[material]] for every face
# transform = [[...], ...]         # raw 4×4 rows, applied before the above

[render]                  # all optional; defaults shown
height = 600              # width = 0 → follows window aspect
samples = 4
max_depth = 5
shadows = true
soft_shadows = false
reflections = true
refractions = true
transparent = false       # true: no background, PNG gets an alpha channel

[photon]
enabled = false
photons_per_light = 100000
light_power = 1000.0       # per light, times its diffuse color
caustic_photons = 100000   # per light, aimed at glass and mirrors; 0 = use the main photons
direct_lighting = "rays"   # or "map": read the direct photon map, as in 2011
radius = { direct = 1.0, indirect = 1.0, caustic = 1.0 }   # max search radius
gather = { direct = 200, indirect = 200, caustic = 80 }    # nearest photons; 0 = all in radius
exposure = { direct = 1.0, indirect = 1.0, caustic = 1.0 }
lookup = "density"         # or "precomputed": nearest estimate made once per photon map
final_gather = 0           # rays per final gather; 0 = read the indirect map
irradiance_cache = true    # interpolate gathers made at sparse points
cache_accuracy = 0.25      # smaller = cache points closer together
```

Each light emits `light_power` times its diffuse color, split over its
photons. Direct light from shadow rays falls off as power / (4π d²), and the
photon estimates measure the same irradiance, so the two add up consistently.
At each surface a photon is stored if the surface has a diffuse part, then
Russian roulette picks a diffuse bounce, mirror reflection, refraction or
absorption in proportion to the material's reflectances. Closed rooms with
light walls get much more bounce light than open scenes, as they should.
`exposure` scales each map's contribution on top.

Caustics come from a separate batch of `caustic_photons` per light. Each light
gets a projection map: the sphere of directions around it, split into
equal-area cells, with the cells whose first hit is glass or a mirror marked.
Caustic photons are emitted only into those cells, carrying the share of the
light's power the cells cover, so nearly all of them end up in caustics
instead of a few percent. The main photons then supply only the direct and
indirect maps.

Each map's estimate uses the `gather` nearest photons, out to `radius` at
most, so it sharpens where photons are dense (caustics) and widens where they
are sparse. With shadow rays the direct map is not read; `exposure.direct`
scales the shadow-ray light instead.

`final_gather` replaces the blotchy indirect map with rays over a point's
hemisphere. Where they land, irradiance comes from points precomputed at every
fourth photon from all three maps, using the indirect radius and count. Rooms
with a small, very bright patch (like a light just under the ceiling) need
thousands of rays per gather to avoid noise.

The irradiance cache (Ward's method) makes that affordable: gathers are made
at a few thousand points, closer together near corners and edges, and
interpolated everywhere else. The cache is filled in passes over ever finer
pixel grids, and each pass's gathers are added in pixel order, so renders stay
deterministic. The box-room scenes use 8192 rays per gather and render in
seconds. `--final-gather N` and `--no-irradiance-cache` set these from the CLI.

### Lights

A light is a point unless it has a `radius` (a glowing sphere) or a `size` (a
one-sided rectangle facing `normal`). Area lights are sampled on a jittered
grid of `shadow_rays`² points per shading point, each with its own shadow ray,
so shadows get real penumbras; `soft_shadows` only affects point lights.
Panels emit like a matte surface, strongest straight ahead. Photons leave
from random points on an area light, and its projection map is built from
rays leaving all over it. Camera and mirror rays see area lights glowing;
gather and shadow rays don't, so their light isn't counted twice.

### Materials

A scene `[[material]]` replaces any MTL material with the same name in every
mesh, or applies to a whole object through `material = "name"`. Unset fields
default to matte gray (kd 0.8, ks 0.3, shininess 32, no reflection or
transmission, ior 1.5).

`assets/objects/sphere.obj` (a unit sphere) and `quad.obj` (a 2×2 floor in
the XZ plane) are handy building blocks. Several of the old meshes are
modeled Z-up (the teapot, the checker planes) or facing +Y (the monkey head)
and need a `rotate`.

### Transparent renders

With `transparent = true`, camera rays that miss everything are left out of
the image instead of showing the background, and PNGs are written as RGBA with
straight alpha. Alpha is the share of a pixel's samples that hit something,
so edges stay anti-aliased. Reflections and refractions still see
`background`. Useful for UI graphics and anything composited later.

### UI controls: knobs, sliders, toggles, buttons, combo boxes and panels

These scenes are controls for audio plugin UIs, made to the layer spec in
zi-audio-plugins' `docs/GRAPHICS_SPEC.md`: canvases in pixels at 1x rendered
at 4x, lit by a softbox from the upper left.

| Scenes | Files | Canvas |
| --- | --- | --- |
| `knob` | `knob-ring`, `-body`, `-pointer`, `-pointer-hover`, `-accent` | 64 × 64 |
| `slider_thumb` | `slider-thumb`, `-thumb-accent` | 24 × 12 |
| `toggle_off`, `toggle_on` | `toggle-off`, `-on`, `-on-accent` | 24 × 24 |
| `button_normal`, `button_down`, `button_on` | `button-normal`, `-hover`, `-down`, `-on`, `-on-accent` | 24 × 24, 9-slice |
| `combo`, `combo_arrow` | `combo-background`, `-background-hover`, `combo-arrow` | 24 × 24, 9-slice; 12 × 12 |
| `panel_frame` | `panel-frame` | 24 × 24, 9-slice |
| (the `background_tile` example) | `background-tile@2x` | 256 × 256 at 2x |

Their meshes come from four generators:

```sh
cargo run --release -p raytrace --example knob -- assets/objects --accent-tip 5 \
    --pointer-raise 1 --bezel-height 3.5 --top-rings 6
cargo run --release -p raytrace --example slider_thumb -- assets/objects
cargo run --release -p raytrace --example toggle -- assets/objects
cargo run --release -p raytrace --example nine_slice -- assets/objects
for s in knob slider_thumb toggle_off toggle_on button_normal button_down button_on combo combo_arrow panel_frame; do
    ./target/release/raytrace layers assets/scenes/$s.toml -o renders/machined --no-preview
done
./target/release/raytrace preview renders/machined
```

The knob is a lathed body (dished top with optional machining rings, rounded
edge, skirt, optional flutes), a raised pointer with an accent tip, and a
value ring: a dark floor in a moat with a bevelled bezel. The thumb is a
rounded fader cap with a groove holding an accent line. The toggle is an LED
push-button: a cap with a domed lens in a small moat, pressed in and lit in
the "on" scene. Buttons and combo boxes are drawn by code as 9-slices (6 px
caps kept, edges and middle stretched), so `nine_slice` keeps every shape
uniform along each edge with its corners inside the caps, and their scenes
use the knob's lights 20 times as far away, so the light's direction (and so
the shading) is the same all along an edge: a raised button, the same pushed
in with an LED strip under the text for "on", and a recessed field with a
lip for the combo box, plus its chevron arrow. The panel frame, which groups
controls, is only a rounded rim and its shadow, empty inside so the window's
background texture shows through.

The background tile isn't ray traced: a mesh fine enough for sub-pixel grain
over a whole tile would run to millions of triangles. The `background_tile`
example shades a periodic height field directly, with the controls' key
light direction, and writes it as a low-contrast overlay (white or black
with a few percent alpha) that tiles exactly. Styles are `powder` (the
default), `brushed` and `perforated`:

```sh
cargo run --release -p raytrace --example background_tile -- renders/machined --style powder
``` Options are listed at the top of each generator in
`crates/raytrace/examples/`.

`raytrace layers` renders each layer of a scene's `[layers]` table as its own
transparent PNG with exact sRGB colors, then `preview.png`: the knob and
slider graphics in the folder composited as the plugins draw them, with value
arcs and track fills in several accent colors on both background colors
(`raytrace preview <dir>` redraws it alone). Objects join a layer with
`layer = "name"`.

```toml
[layers]
prefix = "knob-"                  # files are <prefix><layer><suffix>.png
suffix = "@4x"
rotating = ["pointer", "accent"]  # drawn at 0°, turned by code
masks = ["accent"]                # white with coverage alpha, tinted by code

[layers.also]                     # other layers' objects shown in a layer too
pointer = ["accent"]

[[layers.glow]]                   # an LED glow: translucent core, blurred halo
layer = "accent"
radius = 1.8                      # window units
strength = 0.6                    # halo alpha at the mask's edge
core = 0.85
hot = 0.0                         # fade the core toward its middle (wide LEDs)

[[layers.variant]]                # a copy of a layer, exposed differently
name = "pointer-hover"
from = "pointer"
exposure = 0.5

[[layers.shadow]]                 # shadow catcher
casters = ["pointer", "accent"]
receivers = ["body"]              # empty: a ground plane facing the camera
into = "pointer"                  # merge under a layer; else its own file (name)
opacity = 0.9
# radius / fade: fade out around the centre; edge_fade: fade at the image edges
[[layers.shadow.light]]           # lights for this shadow (else the scene's)
position = [0.0, 60.0, 60.0]
size = [30.0, 30.0]
normal = [0.0, -0.707, -0.707]
```

Layers stack in the order objects first name them. Each is rendered with
the layers below it held out (they block the view but leave the pixel
transparent) and the layers above it hidden from the camera (but still
casting shadows), so it's complete underneath them and drawing the layers in
order gives back the whole render without seams at their edges. Fixed layers leave the rotating layers out of the scene
entirely, so no pointer shadow is baked into a body that doesn't turn. A
rotating part's shadow on a fixed one is merged into the rotating layer
instead; the knob lights it evenly from four sides so the soft halo looks
right at any angle. A shadow is its receivers lit with the casters present
(hidden from the camera) over the receivers lit without them.

### OBJ/MTL extensions

- An `@sphere` line in an OBJ marks it as a perfect sphere, centered on the
  vertex mean with radius reaching the farthest vertex.
- MTL `Ir` / `It` set the reflected / transmitted fractions of light. A
  `newmtl` without `Ir` defaults to 0.3 reflectivity (the original behavior).
- Smoothing groups (`s`) are respected. Files without any `s` lines are
  smooth-shaded except at edges sharper than 60°. Faces are matched by
  vertex position, so meshes that duplicate vertices per face still shade
  smoothly.

## Layout

```
crates/raytrace       library
  src/photon/         tracing photons, projection maps, kd-tree, estimates, precomputed points
  src/render/         renderer: pixel loop, direct light, photon lookups, final gather, image
  src/light.rs        point, sphere and panel lights and how they're sampled
  src/sampling.rs     shared sampling patterns
crates/raytrace-cli   `raytrace` binary
crates/raytrace-viewer  egui interactive viewer (jobs, orbit camera, preview sizing, overlay)
assets/scenes         renderable TOML scenes
assets/objects        OBJ/MTL meshes
crates/raytrace/examples  mesh generators (`cargo run -p raytrace --example ripple_glass -- assets/objects`, `knob`, `slider_thumb`, `toggle`, `nine_slice`), sharing `raytrace::meshgen`
legacy/scenes         original XML scenes
```

## Differences from the 2011 version

Photon mapping now follows Jensen's method: shadow rays for direct light,
k-nearest estimates, final gathering, physical photon power and Russian
roulette. The original stored photons at only half their hits and traced
every branch with split power; `direct_lighting = "map"` still reads the
direct map like the original, but with the new photon tracing. The port also
fixes these bugs:

- The photon emission bias and the diffuse-bounce hemisphere flip were no-ops
  (`dir.sMult(-1.0)` discarded its result). Emission is now uniform, which it
  effectively was. Bounces stay on the correct side of the surface.
- The soft-shadow basis divided by `N.z`, which gave NaN on walls facing X or Y.
  The sample disc only covered j/dim radians, and samples counted occluders
  beyond the light.
- Total internal reflection produced NaN rays; now it reflects.
- Shadow tests used a parametric `t` computed from the x component alone.
- Polygons with more than three vertices lost everything past the first
  triangle; now they are fan-triangulated.
- Photon search used the direct map's disc thickness for all three maps.
- Light positions were interpreted in camera space by the ray tracer. The
  converter moves them to world space so converted scenes match the old
  ray-traced output.

`assets/objects/glassSphere.obj` was missing from the original project. It was
recreated from `chromeSphere.obj`. Its transformed center matches the center
stored in the old scene files.
