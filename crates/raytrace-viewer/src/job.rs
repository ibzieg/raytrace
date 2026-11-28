//! A render running on a background thread, which the UI polls each frame.
//!
//! A job traces photons if the cached maps don't fit its settings, then
//! either renders one quick preview (while the camera moves) or refines the
//! image with progressive interactive passes before the full render.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use glam::{DMat4, DVec3};
use raytrace::scene::{Lookup, PhotonSettings, RenderSettings};
use raytrace::{Image, PhotonMaps, Renderer, Scene, World};

/// Interactive passes averaged at full size before the full render starts.
const REFINE_PASSES: u32 = 16;

#[derive(Clone, Debug)]
pub enum Stage {
    Photons,
    Preview,
    /// Averaging interactive passes; `pass` of `passes` are done.
    Refining {
        pass: u32,
        passes: u32,
    },
    Rendering,
    Done {
        photons: Option<Duration>,
        render: Duration,
    },
    /// A preview-only job (e.g. while dragging the camera) finished: rendered
    /// at 1/`scale` of the size, taking `took`.
    Previewed {
        scale: u32,
        took: Duration,
    },
    Cancelled,
}

pub struct Job {
    pub width: u32,
    pub height: u32,
    pub cancel: AtomicBool,
    /// Linear radiance, rows top-down. Tone mapped by the UI.
    pub pixels: Mutex<Vec<DVec3>>,
    /// Set whenever `pixels` changes; the UI clears it after uploading.
    pub updated: AtomicBool,
    pub rows_done: AtomicUsize,
    pub stage: Mutex<Stage>,
    /// Photon maps built by this job, for the UI to cache.
    pub built_maps: Mutex<Option<Arc<PhotonMaps>>>,
    /// The finished full-precision image, for saving.
    pub image: Mutex<Option<Image>>,
    /// How long the preview took, for the UI to tune the preview size.
    pub preview_time: Mutex<Option<Duration>>,
}

pub struct JobInput {
    pub scene: Arc<Scene>,
    pub world: Arc<World>,
    pub render: RenderSettings,
    pub photon: PhotonSettings,
    /// World-to-camera matrix.
    pub view: DMat4,
    /// Render one quick preview and stop.
    pub preview_only: bool,
    /// The preview renders at 1/`preview_scale` of the size.
    pub preview_scale: u32,
    /// Reused when the photon settings haven't changed since they were built.
    pub cached_maps: Option<Arc<PhotonMaps>>,
}

impl Job {
    pub fn spawn(input: JobInput, ctx: egui::Context) -> Arc<Self> {
        let (width, height) = input.scene.image_size_for(&input.render);
        let (width, height) = (width.max(1), height.max(1));
        let job = Arc::new(Self {
            width,
            height,
            cancel: AtomicBool::new(false),
            pixels: Mutex::new(vec![DVec3::ZERO; (width * height) as usize]),
            updated: AtomicBool::new(true),
            rows_done: AtomicUsize::new(0),
            stage: Mutex::new(Stage::Rendering),
            built_maps: Mutex::new(None),
            image: Mutex::new(None),
            preview_time: Mutex::new(None),
        });
        let worker = job.clone();
        std::thread::spawn(move || worker.run(input, ctx));
        job
    }

    pub fn stage(&self) -> Stage {
        self.stage.lock().unwrap().clone()
    }

    pub fn is_running(&self) -> bool {
        matches!(self.stage(), Stage::Photons | Stage::Preview | Stage::Refining { .. } | Stage::Rendering)
    }

    pub fn progress(&self) -> f32 {
        match self.stage() {
            Stage::Refining { pass, passes } => pass as f32 / passes as f32,
            _ => self.rows_done.load(Ordering::Relaxed) as f32 / self.height as f32,
        }
    }

    fn set_stage(&self, stage: Stage, ctx: &egui::Context) {
        *self.stage.lock().unwrap() = stage;
        ctx.request_repaint();
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn run(&self, input: JobInput, ctx: egui::Context) {
        let (maps, photon_time) = self.photon_maps(&input, &ctx);
        if self.cancelled() {
            return self.set_stage(Stage::Cancelled, &ctx);
        }

        let interactive_render = input.render.interactive();
        let interactive_photon = input.photon.interactive();
        // Precompute the interactive lookups up front (once per photon maps),
        // so preview timings measure only the frame.
        if let Some(m) = &maps
            && interactive_photon.lookup == Lookup::Precomputed
        {
            m.surface_points(&interactive_photon);
        }
        let cam = &input.scene.file.camera;
        let mut renderer = Renderer {
            world: &input.world,
            settings: &interactive_render,
            photons: maps.as_deref(),
            photon_settings: &interactive_photon,
            view: input.view,
            window: cam.window,
            near: cam.near,
            far: cam.far,
            pass: None,
            layer: None,
        };

        if input.preview_only {
            return self.preview(&renderer, input.preview_scale, &ctx);
        }
        let started = Instant::now();
        if !self.refine(&mut renderer, &ctx) {
            return self.set_stage(Stage::Cancelled, &ctx);
        }
        renderer.settings = &input.render;
        renderer.photon_settings = &input.photon;
        renderer.pass = None;
        self.render_full(&renderer, &ctx, photon_time, started);
    }

    /// The cached photon maps, or new ones (and how long they took).
    fn photon_maps(&self, input: &JobInput, ctx: &egui::Context) -> (Option<Arc<PhotonMaps>>, Option<Duration>) {
        if !input.photon.enabled {
            return (None, None);
        }
        if let Some(m) = &input.cached_maps {
            return (Some(m.clone()), None);
        }
        self.set_stage(Stage::Photons, ctx);
        let t = Instant::now();
        let m = Arc::new(PhotonMaps::build(&input.world, &input.photon, 1));
        *self.built_maps.lock().unwrap() = Some(m.clone());
        (Some(m), Some(t.elapsed()))
    }

    /// One interactive frame at 1/`scale` of the size, shown enlarged.
    fn preview(&self, renderer: &Renderer, scale: u32, ctx: &egui::Context) {
        self.set_stage(Stage::Preview, ctx);
        let scale = scale.max(1);
        let started = Instant::now();
        let preview = renderer.render_with(
            (self.width / scale).max(1),
            (self.height / scale).max(1),
            Some(&self.cancel),
            &|_, _| {},
        );
        let Some(preview) = preview else {
            return self.set_stage(Stage::Cancelled, ctx);
        };
        let took = started.elapsed();
        *self.preview_time.lock().unwrap() = Some(took);
        self.blit_upscaled(&preview);
        self.set_stage(Stage::Previewed { scale, took }, ctx);
    }

    /// Averages [`REFINE_PASSES`] interactive passes at full size, showing
    /// the running average. False if cancelled.
    fn refine(&self, renderer: &mut Renderer, ctx: &egui::Context) -> bool {
        let mut sum = vec![DVec3::ZERO; (self.width * self.height) as usize];
        for pass in 0..REFINE_PASSES {
            self.set_stage(Stage::Refining { pass, passes: REFINE_PASSES }, ctx);
            renderer.pass = Some(pass);
            let Some(image) = renderer.render_with(self.width, self.height, Some(&self.cancel), &|_, _| {}) else {
                return false;
            };
            let count = (pass + 1) as f64;
            let mut out = self.pixels.lock().unwrap();
            for ((total, shown), new) in sum.iter_mut().zip(out.iter_mut()).zip(&image.pixels) {
                *total += *new;
                *shown = *total / count;
            }
            drop(out);
            self.updated.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        }
        true
    }

    /// The full-quality render, replacing the refined image row by row.
    fn render_full(&self, renderer: &Renderer, ctx: &egui::Context, photons: Option<Duration>, started: Instant) {
        self.set_stage(Stage::Rendering, ctx);
        let w = self.width as usize;
        let image = renderer.render_with(self.width, self.height, Some(&self.cancel), &|row, pixels| {
            let mut out = self.pixels.lock().unwrap();
            out[row * w..(row + 1) * w].copy_from_slice(pixels);
            drop(out);
            self.rows_done.fetch_add(1, Ordering::Relaxed);
            self.updated.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
        match image {
            Some(image) => {
                *self.image.lock().unwrap() = Some(image);
                self.set_stage(Stage::Done { photons, render: started.elapsed() }, ctx);
            }
            None => self.set_stage(Stage::Cancelled, ctx),
        }
    }

    /// Nearest-neighbor upscale of a preview into the display buffer.
    fn blit_upscaled(&self, preview: &Image) {
        let mut out = self.pixels.lock().unwrap();
        for y in 0..self.height {
            let sy = (y * preview.height / self.height).min(preview.height - 1);
            for x in 0..self.width {
                let sx = (x * preview.width / self.width).min(preview.width - 1);
                out[(y * self.width + x) as usize] = preview.pixels[(sy * preview.width + sx) as usize];
            }
        }
        self.updated.store(true, Ordering::Relaxed);
    }
}
