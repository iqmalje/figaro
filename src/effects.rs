//! Draws the look's moving background, border and highlight on the GPU, where the view left a
//! place for them. A look without any costs nothing.

use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

use rune::AppHandle;
use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::{KIND_EFFECT, Offscreen};
use rune_fx::{
    AuroraParams, DitherParams, DitherPattern, ElectricParams, FillInput, FireParams, FireStyle,
    Fx, FxFrame, FxLayer, FxOptions, FxRenderer, FxSlot, GlowParams, GlowStyle, GradientKind,
    GrainGradientParams, HalftoneParams, LiquidMetalParams, MeshGradientParams, MetaballParams,
    Rgb, Shape, SparkleParams, Stops, SwirlParams, VoronoiParams, WaveParams, rgb,
};

use crate::look::{Edge, Hex, Look, Scene};
use crate::shader::{Brush, Paint, fits};
use crate::style::{SHADOW, tamed};
use crate::ui::Figaro;

/// Marks the places the view leaves for each effect.
pub const SCENE: u32 = 1;
pub const EDGE: u32 = 2;
pub const PICKED: u32 = 3;

/// The side of the picture an effect is first drawn into, in pixels.
const TRIAL: u32 = 64;
/// The most time one frame may move effects on, so they don't jump after Figaro was hidden.
const MAX_STEP: f64 = 0.1;

/// How long an effect takes to appear once it's built.
const FADE: f32 = 0.35;

/// Something built on its own thread, as graphics drivers take up to seconds for a shader.
struct Built<T> {
    result: Arc<OnceLock<T>>,
    /// Seconds it's been drawn, to fade in.
    age: f32,
}

impl<T: Send + Sync + 'static> Built<T> {
    /// Starts building. `app` is told to draw again when it's done; without one, this waits.
    fn start(app: Option<&AppHandle<Figaro>>, build: impl FnOnce() -> T + Send + 'static) -> Self {
        let result = Arc::new(OnceLock::new());
        match app.cloned() {
            None => {
                let _ = result.set(build());
            }
            Some(app) => {
                let result = result.clone();
                thread::spawn(move || {
                    let started = Instant::now();
                    let _ = result.set(build());
                    tracing::info!("built an effect in {:?}", started.elapsed());
                    app.update(|_, _| {});
                });
            }
        }
        // Something waited for is there from the start.
        let age = if result.get().is_some() { FADE } else { 0.0 };
        Self { result, age }
    }

    /// Its opacity after `step` more seconds on screen, or `None` until it's built.
    fn fade(&mut self, step: f32) -> Option<f32> {
        self.result.get()?;
        self.age += step;
        Some((self.age / FADE).min(1.0))
    }
}

/// An effect's renderer, by kind: each has a shader of its own. The lock is only for sharing it
/// between threads, and never waited for.
type Kinds = HashMap<Discriminant<Fx>, Built<Mutex<FxRenderer>>>;

/// Everything on the GPU, for one device and format.
struct Resources {
    device: DeviceKey,
    format: wgpu::TextureFormat,
    kinds: Kinds,
    /// The custom background, and the shader it's built from.
    brush: Option<(Arc<str>, Built<Brush>)>,
}

/// An effect to draw this frame.
struct Layer {
    /// Its place among the frame's instances.
    index: u32,
    layer: FxLayer,
    slot: FxSlot,
}

/// Draws the effects.
pub struct Effects {
    /// To draw again once something is built. Without it, drawing waits for that.
    app: Option<AppHandle<Figaro>>,
    resources: Option<Resources>,
    /// Seconds the effects have run, at the look's speed.
    time: f32,
    is_drawing: bool,
    is_moving: bool,
}

impl Effects {
    /// Draws for `app`'s window, or for a picture without one.
    pub fn new(app: Option<AppHandle<Figaro>>) -> Self {
        Self {
            app,
            resources: None,
            time: 0.0,
            is_drawing: false,
            is_moving: false,
        }
    }
}

/// Builds the renderer for effects like `layer` by drawing it once, out of sight.
fn build(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    is_encoded: bool,
    layer: FxLayer,
) -> FxRenderer {
    let mut fx = FxRenderer::new(device, format, FxOptions { dither: true });
    fx.set_srgb_blend(is_encoded);
    let target = Offscreen::with_format(device, TRIAL, TRIAL, format);
    let frame = FxFrame {
        viewport: [TRIAL, TRIAL],
        scale: 1.0,
        layers: &[layer],
        backdrop: None,
        sources: &[],
    };
    fx.prepare(device, queue, &frame);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        fx.draw_layer(&mut pass, 0);
    }
    queue.submit([encoder.finish()]);
    fx
}

impl Compositor<Figaro> for Effects {
    fn render(&mut self, frame: &mut Frame<'_, Figaro>) {
        let is_still = frame.rt.system_reduced_motion();
        let look = frame.rt.state.look();
        let step = frame.dt.min(MAX_STEP) as f32;
        // At 40%, effects run at the speed they were made for.
        self.time += step * f32::from(look.speed) / 40.0;

        let mut custom = None;
        let mut layers = Vec::new();
        for (index, place) in frame.rt.instances.iter().enumerate() {
            if place.params[1] != KIND_EFFECT {
                continue;
            }
            let index = index as u32;
            let scale = place.params[3];
            let [x, y, w, h] = place.rect.map(|side| side / scale);
            let radius = place.radii.iter().fold(0.0f32, |a, r| a.max(r.abs())) / scale;
            let mark = frame.rt.marks.get(index as usize).copied();
            let mark = mark.unwrap_or_default();
            // The view sends the opacity along, and what text needs.
            let [opacity, darkest, brightest, _] = place.uv;
            if mark == SCENE
                && let Some(shader) = frame.rt.state.shader()
            {
                let paint = Paint {
                    // One pose, a little into it.
                    time: if is_still { 10.0 } else { self.time },
                    opacity,
                    limits: [darkest, brightest],
                    background: look.background.0,
                    accent: look.accent.unwrap_or(color(look, 0)).0,
                    colors: look.colors.iter().map(|c| c.0).collect(),
                };
                custom = Some((index, shader, place.rect, (radius * scale, scale), paint));
                continue;
            }
            let Some(fx) = effect(mark, look, [darkest, brightest]) else {
                continue;
            };
            let layer: FxLayer = fx.on(Shape::rounded(x, y, w, h, radius));
            layers.push(Layer {
                index,
                layer: layer.at(self.time).opacity(opacity).reduced(is_still),
                slot: FxSlot::default().scale(scale).clip(place.clip, place.fade),
            });
        }
        self.is_drawing = !layers.is_empty() || custom.is_some();
        self.is_moving = false;
        if !self.is_drawing {
            return frame.draw_ui();
        }

        let (device, queue, size) = (frame.device, frame.queue, frame.size);
        let (format, is_encoded, key) = (frame.format, frame.srgb_blend(), frame.device_key());
        let app = self.app.as_ref();
        let is_usable = |r: &Resources| r.device == key && r.format == format;
        if !self.resources.as_ref().is_some_and(is_usable) {
            self.resources = None;
        }
        let resources = self.resources.get_or_insert_with(|| Resources {
            device: key,
            format,
            kinds: HashMap::new(),
            brush: None,
        });

        let mut is_fading = false;
        let mut faded = |built: Option<f32>| {
            is_fading |= built.is_some_and(|share| share < 1.0);
            built
        };
        // Which renderer draws each place, and as which of its layers.
        let mut places = HashMap::new();
        let mut kinds: Vec<Discriminant<Fx>> =
            layers.iter().map(|l| discriminant(&l.layer.fx)).collect();
        kinds.sort_by_key(|kind| {
            layers
                .iter()
                .position(|l| discriminant(&l.layer.fx) == *kind)
        });
        kinds.dedup();
        for kind in kinds {
            let of_kind = layers.iter().filter(|l| discriminant(&l.layer.fx) == kind);
            let (mut mine, mut slots) = (Vec::new(), Vec::new());
            for Layer { index, layer, slot } in of_kind {
                places.insert(*index, (kind, mine.len()));
                mine.push(layer.clone());
                slots.push(*slot);
            }
            let built = resources.kinds.entry(kind).or_insert_with(|| {
                let (device, queue) = (device.clone(), queue.clone());
                let mut trial = mine[0].clone();
                trial.shape = Shape::rounded(8.0, 8.0, 48.0, 48.0, 4.0);
                Built::start(app, move || {
                    Mutex::new(build(&device, &queue, format, is_encoded, trial))
                })
            });
            let Some(share) = faded(built.fade(step)) else {
                places.retain(|_, (k, _)| *k != kind);
                continue;
            };
            for layer in &mut mine {
                layer.opacity *= share;
            }
            let all = FxFrame {
                viewport: [size.0, size.1],
                scale: 1.0,
                layers: &mine,
                backdrop: None,
                sources: &[],
            };
            if let Some(mut fx) = built.result.get().and_then(|fx| fx.try_lock().ok()) {
                fx.set_srgb_blend(is_encoded);
                fx.prepare_with_slots(device, queue, &all, &slots);
            }
        }
        if let Some((_, shader, rect, corners, paint)) = &mut custom {
            if !resources.brush.as_ref().is_some_and(|(s, _)| s == shader) {
                let (device, source) = (device.clone(), shader.clone());
                let build = move || Brush::new(&device, format, &source);
                resources.brush = Some((shader.clone(), Built::start(app, build)));
            }
            if let Some((_, built)) = &mut resources.brush
                && let Some(share) = faded(built.fade(step))
                && let Some(brush) = built.result.get()
            {
                paint.opacity *= share;
                let target = [size.0 as f32, size.1 as f32];
                brush.set(queue, *rect, target, *corners, is_encoded, paint);
            }
        }
        self.is_moving =
            frame.rt.state.is_shown() && (is_fading || (look.is_moving() && !is_still));

        let clear = frame.rt.clear_color();
        let rt = &mut *frame.rt;
        frame
            .ui
            .prepare(device, queue, &mut rt.text.atlas, &rt.instances, size);
        frame
            .ui
            .draw_with(frame.encoder, frame.target, clear, &mut |pass, site| {
                if !fits(site, format) {
                    return;
                }
                if let Some((kind, layer)) = places.get(&site.index) {
                    let built = resources.kinds.get(kind).and_then(|b| b.result.get());
                    if let Some(fx) = built.and_then(|fx| fx.try_lock().ok()) {
                        fx.draw_layer_in(pass, site.format, site.origin, *layer);
                    }
                } else if custom.as_ref().is_some_and(|c| c.0 == site.index)
                    && let Some((_, built)) = &resources.brush
                    && let Some(brush) = built.result.get()
                {
                    brush.draw(pass);
                }
            });
    }

    fn release_gpu(&mut self) {
        self.resources = None;
    }

    fn animating(&self) -> bool {
        self.is_moving
    }

    fn draws_own(&self) -> bool {
        self.is_drawing
    }
}

/// The effect for a place, if the look has one there.
fn effect(mark: u32, look: &Look, limits: [f32; 2]) -> Option<Fx> {
    match mark {
        SCENE => {
            let mut look = look.clone();
            if look.scene != Scene::Metal {
                for color in &mut look.colors {
                    *color = tamed(*color, limits);
                }
            }
            scene(&look)
        }
        EDGE => edge(look),
        PICKED => {
            let accent = look.accent.unwrap_or(color(look, 0));
            Some(Fx::glow(GlowParams {
                style: GlowStyle::Neon,
                color: rgb(accent.0),
                radius: 7.0,
                intensity: 0.7,
                ..Default::default()
            }))
        }
        _ => None,
    }
}

/// One of the look's colours, starting over after the last.
fn color(look: &Look, index: usize) -> Hex {
    let count = look.colors.len().max(1);
    let color = look.colors.get(index % count);
    color.copied().unwrap_or(look.background)
}

/// What fills the panel.
fn scene(look: &Look) -> Option<Fx> {
    let one = |index| -> Rgb { rgb(color(look, index).0) };
    let raw: Vec<u32> = look.colors.iter().map(|c| c.0).collect();
    let colors = Stops::hex(&raw);
    let base = rgb(look.background.0);
    // From the panel's own colour into the look's, for effects that draw a pattern.
    let ramp = Stops::hex(&[&[look.background.0], raw.as_slice()].concat());
    Some(match look.scene {
        Scene::None | Scene::Picture | Scene::Custom => return None,
        Scene::Aurora => Fx::aurora(AuroraParams {
            a: one(0),
            b: one(1),
            c: one(2),
            scale: 190.0,
            intensity: 1.0,
            feather: 0.0,
            ..Default::default()
        }),
        Scene::Mesh => Fx::fill(MeshGradientParams {
            colors,
            drift: 0.2,
            ..MeshGradientParams::dusk()
        }),
        Scene::Ink => Fx::fill(SwirlParams {
            colors: ramp,
            scale: 200.0,
            ..SwirlParams::ink()
        }),
        Scene::Waves => Fx::fill(WaveParams {
            colors: ramp,
            ..WaveParams::sea()
        }),
        Scene::Lava => Fx::fill(MetaballParams {
            colors,
            base,
            count: 8,
            size: 0.13,
            ..MetaballParams::lava()
        }),
        Scene::Glass => Fx::fill(VoronoiParams {
            colors,
            edge_color: base,
            scale: 76.0,
            edge: 2.5,
            ..VoronoiParams::stained()
        }),
        Scene::Pixels => Fx::fill(DitherParams {
            pattern: DitherPattern::Bayer8,
            input: FillInput::Noise,
            colors: ramp,
            pixel: 4.0,
            scale: 220.0,
            ..DitherParams::handheld()
        }),
        Scene::Dots => Fx::fill(HalftoneParams {
            input: FillInput::Linear,
            ink: one(0),
            base,
            // Finer than text's strokes, so letters keep their shapes.
            cell: 4.0,
            ..HalftoneParams::print()
        }),
        Scene::Grain => Fx::fill(GrainGradientParams {
            kind: GradientKind::Linear,
            colors: ramp,
            ..GrainGradientParams::ember()
        }),
        Scene::Metal => Fx::fill(LiquidMetalParams {
            tint: one(0),
            light: one(1),
            scale: 240.0,
            ..LiquidMetalParams::gunmetal()
        }),
        Scene::Stars => Fx::sparkles(SparkleParams {
            color: one(0),
            count: 40,
            size: 6.0,
            life: 2.6,
            margin: 0.0,
            ..Default::default()
        }),
    })
}

/// What runs around the panel. It must fit into the window's margin.
fn edge(look: &Look) -> Option<Fx> {
    let one = |index| -> Rgb { rgb(color(look, index).0) };
    let accent = rgb(look.accent.unwrap_or(color(look, 0)).0);
    let glow = |style, intensity| GlowParams {
        style,
        color: accent,
        intensity,
        radius: 12.0,
        ..Default::default()
    };
    Some(match look.edge {
        Edge::None => return None,
        Edge::Glow => Fx::glow(glow(GlowStyle::Soft, 0.8)),
        Edge::Neon => Fx::glow(glow(GlowStyle::Neon, 1.0)),
        Edge::Rainbow => Fx::glow(GlowParams {
            color: one(0),
            core: one(1),
            third: one(2),
            aura_speed: 0.25,
            ..glow(GlowStyle::Aura, 1.0)
        }),
        Edge::Lightning => Fx::electric(ElectricParams {
            color: accent,
            ..ElectricParams::charged()
        }),
        Edge::Fire => Fx::fire(FireParams {
            style: FireStyle::Border,
            low: one(0),
            mid: one(1),
            hot: one(2),
            height: SHADOW * 0.7,
            ..Default::default()
        }),
        Edge::Chrome => Fx::fill(
            LiquidMetalParams {
                bevel: 3.0,
                ..LiquidMetalParams::chrome()
            }
            .border(3.0),
        ),
    })
}
