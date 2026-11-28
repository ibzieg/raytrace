//! Scene description (TOML on disk).
//!
//! All positions in the file are in world space. Matrices are written as four
//! rows, so `transform[r][c]` is row `r`, column `c`, and translation lives in
//! the last column.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use glam::{DMat4, DVec3, DVec4};
use serde::{Deserialize, Serialize};

use crate::material::Material;
use crate::mesh::{Mesh, load_obj};

pub type Rows4 = [[f64; 4]; 4];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneFile {
    pub camera: CameraDef,
    #[serde(default, rename = "light", skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<LightDef>,
    #[serde(default, rename = "object", skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectDef>,
    /// Materials that replace same-named MTL materials in every mesh, or that
    /// objects select with `material = "name"`.
    #[serde(default, rename = "material", skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<MaterialDef>,
    #[serde(default)]
    pub render: RenderSettings,
    #[serde(default)]
    pub photon: PhotonSettings,
    /// How `raytrace layers` splits the scene into separate images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<LayersDef>,
}

/// Splits a scene into layers rendered as separate transparent images, for
/// UI graphics that code stacks and turns (such as a knob whose pointer
/// rotates over a fixed body). Objects join a layer with `layer = "name"`.
///
/// Layers stack in the order objects first name them, bottom first. Each is
/// rendered with the layers below it held out and the layers above it
/// hidden from the camera (but still casting shadows), so drawing them in
/// order gives back the whole render. Fixed layers leave the rotating
/// layers' objects out of the scene entirely, so nothing of them (such as
/// their shadows) is baked into what doesn't turn.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LayersDef {
    /// Output files are `<prefix><layer><suffix>.png`, e.g. `knob-` +
    /// `body` + `@4x`.
    pub prefix: String,
    pub suffix: String,
    /// Layers that turn with the control's value.
    pub rotating: Vec<String>,
    /// Layers written as white masks with coverage in alpha, for code to
    /// tint.
    pub masks: Vec<String>,
    /// Other layers' objects to show in a layer as well, e.g.
    /// `pointer = ["accent"]` draws the accent tip in the pointer layer too,
    /// so a translucent accent mask over it has something to show through.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub also: BTreeMap<String, Vec<String>>,
    /// Extra copies of a layer, exposed differently (e.g. a brighter hover
    /// pointer).
    #[serde(rename = "variant", skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<LayerVariant>,
    /// Soft shadows, made with shadow catchers.
    #[serde(rename = "shadow", skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<ShadowDef>,
    /// Glows added around mask layers.
    #[serde(rename = "glow", skip_serializing_if = "Vec::is_empty")]
    pub glows: Vec<GlowDef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerVariant {
    pub name: String,
    /// The layer it copies.
    pub from: String,
    /// Stops added to the display exposure.
    #[serde(default)]
    pub exposure: f64,
}

/// A shadow: black, with alpha for how much light the casters block on the
/// receivers (or on a matte ground plane facing the camera). It's written
/// as its own layer, or merged under an existing layer with `into`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowDef {
    /// Output layer name, when not merged `into` another layer.
    pub name: String,
    /// Layers whose objects cast the shadow (hidden from the camera).
    pub casters: Vec<String>,
    /// Layers the shadow falls on. Empty = a ground plane through `ground`.
    pub receivers: Vec<String>,
    /// Merge the shadow under this layer instead of writing it separately,
    /// e.g. a rotating pointer's shadow on the fixed body, which must turn
    /// with the pointer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    /// Lights for the shadow pass alone; the scene's lights when empty.
    #[serde(rename = "light", skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<LightDef>,
    /// A point on the ground plane. Keep it a little below the casters'
    /// bases, so camera rays passing through them still reach it.
    pub ground: [f64; 3],
    /// Scales the alpha: 1 = a fully blocked spot is opaque black.
    pub opacity: f64,
    /// Fade the shadow to nothing at this distance from the image centre,
    /// in window units, starting `fade` before it. None = no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    pub fade: f64,
    /// Fade the shadow to nothing at the image's edges over this many
    /// window units, so a shadow that reaches them isn't cut off. 0 = none.
    pub edge_fade: f64,
}

impl Default for ShadowDef {
    fn default() -> Self {
        Self {
            name: "shadow".into(),
            casters: Vec::new(),
            receivers: Vec::new(),
            into: None,
            lights: Vec::new(),
            ground: [0.0, 0.0, -0.01],
            opacity: 1.0,
            radius: None,
            fade: 2.0,
            edge_fade: 0.0,
        }
    }
}

/// A soft glow around a mask layer, so the tinted part reads as lit (an
/// LED): the mask's coverage is blurred and added around it, and the core
/// is made translucent so what's under it (a bright, untinted surface)
/// shows through as a hot centre.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GlowDef {
    pub layer: String,
    /// Blur radius (Gaussian sigma) in window units.
    pub radius: f64,
    /// Alpha of the glow right next to the core.
    pub strength: f64,
    /// Alpha of the core itself.
    pub core: f64,
    /// How much the core fades toward its middle (0..1), so the surface
    /// under it shows through as a hot centre. Matters for wide shapes.
    pub hot: f64,
}

impl Default for GlowDef {
    fn default() -> Self {
        Self { layer: String::new(), radius: 1.5, strength: 0.6, core: 0.85, hot: 0.0 }
    }
}

/// The camera looks down its local -Z axis. The image covers `window` on the
/// near plane, as with OpenGL's `glFrustum`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CameraDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eye: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f64; 3]>,
    /// World-to-camera matrix; an alternative to eye/target/up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_matrix: Option<Rows4>,
    pub near: f64,
    pub far: f64,
    pub window: Window,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Window {
    pub left: f64,
    pub right: f64,
    pub bottom: f64,
    pub top: f64,
}

impl Window {
    pub fn aspect(&self) -> f64 {
        (self.right - self.left) / (self.top - self.bottom)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LightDef {
    /// Center of the light.
    pub position: [f64; 3],
    #[serde(default = "one3")]
    pub diffuse: [f64; 3],
    #[serde(default = "one3")]
    pub specular: [f64; 3],
    /// Makes this a glowing sphere of this radius.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    /// Makes this a one-sided rectangular panel, width by height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 2]>,
    /// The direction a panel faces.
    #[serde(default = "down", skip_serializing_if = "is_down")]
    pub normal: [f64; 3],
}

fn down() -> [f64; 3] {
    [0.0, -1.0, 0.0]
}

fn is_down(n: &[f64; 3]) -> bool {
    *n == down()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectDef {
    /// OBJ path, relative to the scene file.
    pub mesh: PathBuf,
    /// Object-to-world matrix (rows). Identity when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Rows4>,
    /// Convenience placement, applied after `transform` as
    /// translate · rotate · scale. Rotation is in degrees about X, then Y,
    /// then Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Scale>,
    /// Name of a scene `[[material]]` to use for every face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The `[layers]` layer this object is drawn in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scale {
    Uniform(f64),
    Axes([f64; 3]),
}

impl ObjectDef {
    pub fn new(mesh: impl Into<PathBuf>) -> Self {
        Self {
            mesh: mesh.into(),
            transform: None,
            translate: None,
            rotate: None,
            scale: None,
            material: None,
            layer: None,
        }
    }

    /// Object-to-world matrix.
    pub fn model_matrix(&self) -> DMat4 {
        let base = self.transform.as_ref().map_or(DMat4::IDENTITY, rows_to_mat);
        let t = DMat4::from_translation(self.translate.map_or(DVec3::ZERO, DVec3::from));
        let [rx, ry, rz] = self.rotate.unwrap_or_default().map(f64::to_radians);
        let r = DMat4::from_rotation_z(rz) * DMat4::from_rotation_y(ry) * DMat4::from_rotation_x(rx);
        let s = DMat4::from_scale(match self.scale {
            None => DVec3::ONE,
            Some(Scale::Uniform(k)) => DVec3::splat(k),
            Some(Scale::Axes(v)) => v.into(),
        });
        t * r * s * base
    }
}

/// A material defined in the scene file. Unlike MTL `newmtl` blocks (which
/// keep the original renderer's defaults), unspecified fields here default
/// to a plain matte gray.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaterialDef {
    pub name: String,
    #[serde(default)]
    pub ka: [f64; 3],
    #[serde(default = "gray3")]
    pub kd: [f64; 3],
    #[serde(default = "spec3")]
    pub ks: [f64; 3],
    #[serde(default = "default_shininess")]
    pub shininess: f64,
    #[serde(default)]
    pub reflectivity: f64,
    #[serde(default)]
    pub transmissivity: f64,
    #[serde(default = "default_ior")]
    pub ior: f64,
}

impl MaterialDef {
    pub fn to_material(&self) -> Material {
        Material {
            name: self.name.clone(),
            ka: self.ka.into(),
            kd: self.kd.into(),
            ks: self.ks.into(),
            shininess: self.shininess,
            reflectivity: self.reflectivity,
            transmissivity: self.transmissivity,
            ior: self.ior,
        }
    }
}

fn gray3() -> [f64; 3] {
    [0.8; 3]
}

fn spec3() -> [f64; 3] {
    [0.3; 3]
}

fn default_shininess() -> f64 {
    32.0
}

fn default_ior() -> f64 {
    1.5
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderSettings {
    /// Image width in pixels. 0 = derive from `height` and the window aspect.
    pub width: u32,
    pub height: u32,
    /// Samples per pixel (n-rooks distributed). 1 = a single ray through the
    /// pixel center.
    pub samples: u32,
    /// Maximum recursion depth for reflection / refraction rays.
    pub max_depth: u32,
    pub shadows: bool,
    pub soft_shadows: bool,
    /// Soft shadows cast `shadow_rays`² rays.
    pub shadow_rays: u32,
    /// Radius of the soft shadow sample disc.
    pub shadow_jitter: f64,
    pub reflections: bool,
    pub refractions: bool,
    pub background: [f64; 3],
    /// Checkerboard on the far plane instead of a flat background.
    pub checker_background: bool,
    /// Leave the background out of the image: camera rays that miss
    /// everything are transparent and PNGs get an alpha channel. Reflections
    /// and refractions still see `background`.
    pub transparent: bool,
}

impl RenderSettings {
    /// Settings for a live preview, such as while moving the camera: one
    /// sample per pixel and one shadow ray per light.
    pub fn interactive(&self) -> Self {
        Self { samples: 1, shadow_rays: 1, ..self.clone() }
    }
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: 0,
            height: 600,
            samples: 4,
            max_depth: 5,
            shadows: true,
            soft_shadows: false,
            shadow_rays: 4,
            shadow_jitter: 0.25,
            reflections: true,
            refractions: true,
            background: [0.0; 3],
            checker_background: false,
            transparent: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotonSettings {
    /// Shade with photon maps instead of Phong lighting.
    pub enabled: bool,
    pub photons_per_light: u32,
    pub max_depth: u32,
    /// Power each light emits, times its diffuse color. Direct light falls
    /// off as power / (4π d²).
    pub light_power: f64,
    /// Extra photons per light aimed only at glass and mirrors, which supply
    /// the caustic map. 0 takes caustics from the main photons instead.
    pub caustic_photons: u32,
    pub direct_lighting: DirectLighting,
    /// How shading reads the maps.
    pub lookup: Lookup,
    /// Maximum search radius of each map's estimate.
    pub radius: PhotonTriple,
    pub exposure: PhotonTriple,
    pub gather: GatherCounts,
    /// Rays per final gather for indirect light; 0 reads the indirect map
    /// directly, which is faster but blotchy. Rooms with small, very bright
    /// patches (a light near a wall) need thousands to avoid noise, which the
    /// irradiance cache makes affordable.
    pub final_gather: u32,
    /// Interpolate final gathers from sparse points (Ward's irradiance
    /// cache) instead of gathering at every shading point.
    pub irradiance_cache: bool,
    /// Largest interpolation error the cache allows; smaller places records
    /// closer together.
    pub cache_accuracy: f64,
}

impl Default for PhotonSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            photons_per_light: 100_000,
            max_depth: 5,
            light_power: 1000.0,
            caustic_photons: 100_000,
            direct_lighting: DirectLighting::default(),
            lookup: Lookup::default(),
            radius: PhotonTriple { direct: 1.0, indirect: 1.0, caustic: 1.0 },
            exposure: PhotonTriple { direct: 1.0, indirect: 1.0, caustic: 1.0 },
            gather: GatherCounts::default(),
            final_gather: 0,
            irradiance_cache: true,
            cache_accuracy: 0.25,
        }
    }
}

impl PhotonSettings {
    /// Settings for a live preview: precomputed lookups instead of density
    /// estimates, and no final gathering. The photon maps themselves are
    /// unchanged, so they can be shared with full renders.
    pub fn interactive(&self) -> Self {
        Self { lookup: Lookup::Precomputed, final_gather: 0, ..self.clone() }
    }

    /// Whether maps built with `other` can be reused with these settings;
    /// the rest only affects how they are read.
    pub fn same_emission(&self, other: &Self) -> bool {
        self.photons_per_light == other.photons_per_light
            && self.max_depth == other.max_depth
            && self.light_power == other.light_power
            && self.caustic_photons == other.caustic_photons
    }
}

/// How photon-mapped renders light surfaces directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DirectLighting {
    /// Shadow rays to each light, as in Jensen's method.
    #[default]
    Rays,
    /// The direct photon map's estimate, as the 2011 version did. Faster but
    /// blotchy.
    Map,
}

/// How shading reads the photon maps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lookup {
    /// A density estimate from the nearest photons at every shading point.
    #[default]
    Density,
    /// The nearest of the estimates made once at photon positions: much
    /// faster, slightly blurrier. Final gathering, when on, still supplies
    /// indirect light its own way.
    Precomputed,
}

/// Photons gathered per estimate: the nearest this many within the map's
/// radius. 0 takes every photon within the radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatherCounts {
    pub direct: u32,
    pub indirect: u32,
    pub caustic: u32,
}

impl Default for GatherCounts {
    fn default() -> Self {
        Self { direct: 200, indirect: 200, caustic: 80 }
    }
}

/// One value for each of the three photon maps.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotonTriple {
    pub direct: f64,
    pub indirect: f64,
    pub caustic: f64,
}

fn one3() -> [f64; 3] {
    [1.0; 3]
}

pub fn rows_to_mat(rows: &Rows4) -> DMat4 {
    DMat4::from_cols_array_2d(rows).transpose()
}

pub fn mat_to_rows(m: &DMat4) -> Rows4 {
    m.transpose().to_cols_array_2d()
}

impl CameraDef {
    pub fn view_matrix(&self) -> Result<DMat4> {
        if let Some(rows) = &self.view_matrix {
            return Ok(rows_to_mat(rows));
        }
        match (self.eye, self.target) {
            (Some(eye), Some(target)) => Ok(look_at(eye.into(), target.into(), self.up.map_or(DVec3::Y, DVec3::from))),
            _ => bail!("camera needs either `view_matrix` or `eye` + `target`"),
        }
    }
}

/// Applies scene materials to a mesh: an object's `material` replaces every
/// face's material, and scene materials replace same-named MTL ones.
fn apply_materials(mesh: &mut Mesh, object: &ObjectDef, scene: &HashMap<&str, Material>) -> Result<()> {
    if let Some(name) = &object.material {
        let m = scene
            .get(name.as_str())
            .with_context(|| format!("{}: no [[material]] named '{name}'", object.mesh.display()))?;
        mesh.materials = vec![m.clone()];
        for t in &mut mesh.triangles {
            t.material = 0;
        }
        return Ok(());
    }
    for (i, m) in mesh.materials.iter_mut().enumerate() {
        if let Some(over) = scene.get(m.name.as_str()) {
            *m = over.clone();
            mesh.unresolved_materials.retain(|&u| u != i);
        }
    }
    if !mesh.unresolved_materials.is_empty() {
        for w in &mesh.warnings {
            eprintln!("warning: {w}");
        }
        for &i in &mesh.unresolved_materials {
            eprintln!(
                "warning: {}: material '{}' not found; using defaults",
                object.mesh.display(),
                mesh.materials[i].name
            );
        }
    }
    Ok(())
}

/// Right-handed world-to-camera matrix, like `gluLookAt`.
pub fn look_at(eye: DVec3, target: DVec3, up: DVec3) -> DMat4 {
    let f = (target - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    DMat4::from_cols(
        DVec4::new(s.x, u.x, -f.x, 0.0),
        DVec4::new(s.y, u.y, -f.y, 0.0),
        DVec4::new(s.z, u.z, -f.z, 0.0),
        DVec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

/// A scene file with its meshes loaded.
pub struct Scene {
    pub file: SceneFile,
    pub view: DMat4,
    pub objects: Vec<(Mesh, DMat4)>,
}

impl Scene {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let file: SceneFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new("."));
        Self::from_file(file, base)
    }

    pub fn from_file(file: SceneFile, base_dir: &Path) -> Result<Self> {
        let view = file.camera.view_matrix()?;
        let scene_materials: HashMap<&str, Material> =
            file.materials.iter().map(|m| (m.name.as_str(), m.to_material())).collect();
        let objects = file
            .objects
            .iter()
            .map(|o| {
                let mut mesh = load_obj(&base_dir.join(&o.mesh))?;
                apply_materials(&mut mesh, o, &scene_materials)?;
                Ok((mesh, o.model_matrix()))
            })
            .collect::<Result<_>>()?;
        Ok(Self { file, view, objects })
    }

    /// Output size, deriving a missing dimension from the window aspect so
    /// pixels stay square.
    pub fn image_size(&self) -> (u32, u32) {
        self.image_size_for(&self.file.render)
    }

    /// [`Scene::image_size`] with settings other than the scene's own.
    pub fn image_size_for(&self, r: &RenderSettings) -> (u32, u32) {
        let aspect = self.file.camera.window.aspect();
        match (r.width, r.height) {
            (0, 0) => ((600.0 * aspect).round() as u32, 600),
            (0, h) => (((h as f64) * aspect).round() as u32, h),
            (w, 0) => (w, ((w as f64) / aspect).round() as u32),
            (w, h) => (w, h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_composes_translate_rotate_scale() {
        let o = ObjectDef {
            translate: Some([1.0, 2.0, 3.0]),
            rotate: Some([0.0, 90.0, 0.0]),
            scale: Some(Scale::Uniform(2.0)),
            ..ObjectDef::new("x.obj")
        };
        // Scale, then rotate +X onto -Z, then translate.
        let p = o.model_matrix().transform_point3(DVec3::X);
        assert!(p.abs_diff_eq(DVec3::new(1.0, 2.0, 1.0), 1e-12), "{p}");
    }

    #[test]
    fn parses_scene_materials_and_scale_forms() {
        let file: SceneFile = toml::from_str(
            r#"
            [camera]
            eye = [0, 0, 5]
            target = [0, 0, 0]
            near = 1
            far = 100
            window = { left = -1, right = 1, bottom = -1, top = 1 }
            [[material]]
            name = "glass"
            transmissivity = 0.9
            [[object]]
            mesh = "a.obj"
            scale = [1, 2, 3]
            material = "glass"
            [[object]]
            mesh = "b.obj"
            scale = 0.5
            "#,
        )
        .unwrap();
        assert!(matches!(file.objects[0].scale, Some(Scale::Axes([1.0, 2.0, 3.0]))));
        assert!(matches!(file.objects[1].scale, Some(Scale::Uniform(0.5))));
        let m = file.materials[0].to_material();
        assert_eq!((m.transmissivity, m.reflectivity, m.ior), (0.9, 0.0, 1.5));
    }

    #[test]
    fn parses_layers() {
        let file: SceneFile = toml::from_str(
            r#"
            [camera]
            eye = [0, 0, 5]
            target = [0, 0, 0]
            near = 1
            far = 100
            window = { left = -1, right = 1, bottom = -1, top = 1 }
            [[object]]
            mesh = "body.obj"
            layer = "body"
            [layers]
            prefix = "knob-"
            rotating = ["pointer"]
            [[layers.variant]]
            name = "pointer-hover"
            from = "pointer"
            exposure = 0.5
            [layers.also]
            pointer = ["accent"]
            [[layers.shadow]]
            casters = ["body"]
            radius = 30
            [[layers.shadow.light]]
            position = [0, 0, 100]
            [[layers.shadow]]
            casters = ["pointer"]
            receivers = ["body"]
            into = "pointer"
            [[layers.glow]]
            layer = "accent"
            radius = 2
            "#,
        )
        .unwrap();
        assert_eq!(file.objects[0].layer.as_deref(), Some("body"));
        let layers = file.layers.unwrap();
        assert_eq!((layers.prefix.as_str(), layers.suffix.as_str()), ("knob-", ""));
        assert_eq!(layers.variants[0].exposure, 0.5);
        assert_eq!(layers.also["pointer"], ["accent"]);
        let shadow = &layers.shadows[0];
        assert_eq!((shadow.name.as_str(), shadow.opacity, shadow.radius), ("shadow", 1.0, Some(30.0)));
        assert_eq!(shadow.ground, [0.0, 0.0, -0.01]);
        assert_eq!(shadow.lights.len(), 1);
        assert_eq!((layers.shadows[1].receivers.len(), layers.shadows[1].into.as_deref()), (1, Some("pointer")));
        assert_eq!((layers.glows[0].radius, layers.glows[0].core), (2.0, 0.85));
    }
}
