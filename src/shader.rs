//! Animated backgrounds written by the user or an agent.
//!
//! One is a WGSL function giving a colour for each point behind the list. That's all it can do:
//! it has no files, keys or state, its loops end, and its brightness is held where text on it
//! stays readable. It runs on a device of its own before Figaro's window ever draws it.

use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use rune::render::{EffectSite, Gpu, OFFSCREEN_FORMAT, Offscreen};
use wgpu::naga::front::wgsl;
use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};

/// The end of every background's file name.
pub const ENDING: &str = ".wgsl";
/// Remembers which backgrounds were checked, beside them.
const CHECKED: &str = "checked.txt";
/// The longest source, in bytes.
const MAX_SOURCE: usize = 32 * 1024;
/// The longest one frame may take, so a background never slows the PC down.
const MAX_FRAME: Duration = Duration::from_millis(4);
/// The panel's size when it's measured, in pixels.
const TRIAL: (u32, u32) = (720, 486);
/// Colours a background can ask for.
const COLORS: usize = 5;
/// The uniform's length, in floats: six vectors and the colours.
const UNIFORM: usize = 4 * (6 + COLORS);

/// Goes after the user's source, so that errors have their line numbers.
const WRAPPER: &str = include_str!("shader.wgsl");
/// Goes into every loop. The budget is one point's, across all its loops.
const GUARD: &str = " figaro_steps += 1u; if (figaro_steps > 2000u) { break; } ";

/// What a background is drawn with.
pub struct Paint {
    pub time: f32,
    pub opacity: f32,
    /// The least and most luminance text stays readable on.
    pub limits: [f32; 2],
    /// `0xRRGGBB`.
    pub background: u32,
    pub accent: u32,
    pub colors: Vec<u32>,
}

/// Checks a background's source and makes the whole shader from it.
pub fn compile(source: &str) -> Result<String> {
    ensure!(source.len() <= MAX_SOURCE, "it's longer than 32 KB");
    let code = without_comments(source);
    ensure!(
        !code.contains('@'),
        "it can't have attributes such as @group"
    );
    ensure!(!code.contains("figaro_"), "names with figaro_ are taken");
    ensure!(!code.contains("var<"), "it can't have var<...> globals");
    let shader = format!("{}\n{WRAPPER}", guarded(&code)?);
    let at = |line: Option<u32>| match line {
        Some(line) if line as usize <= source.lines().count() => format!("line {line}: "),
        _ => String::new(),
    };
    let module = wgsl::parse_str(&shader).map_err(|e| {
        let line = e.location(&shader).map(|l| l.line_number);
        anyhow!("{}{}", at(line), e.message())
    })?;
    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    validator.validate(&module).map_err(|e| {
        let line = e.location(&shader).map(|l| l.line_number);
        let why = anyhow!(e.into_inner());
        anyhow!("{}{why:#}", at(line))
    })?;
    Ok(shader)
}

/// `source` with every comment blanked, keeping its lines.
fn without_comments(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find("/*").into_iter().chain(rest.find("//")).min() {
        code.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else {
            // Block comments nest.
            let (mut depth, mut at) = (0, 0);
            loop {
                match rest.as_bytes().get(at..at + 2) {
                    Some(b"/*") => (depth, at) = (depth + 1, at + 2),
                    Some(b"*/") => (depth, at) = (depth - 1, at + 2),
                    Some(_) => at += 1,
                    None => break rest.len(),
                }
                if depth == 0 {
                    break at;
                }
            }
        };
        code.push(' ');
        code.extend(rest[..end].chars().filter(|c| *c == '\n'));
        rest = &rest[end..];
    }
    code + rest
}

/// `code` with a budget in every loop.
fn guarded(code: &str) -> Result<String> {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(start) = rest.find(is_name) {
        let end = rest[start..].find(|c| !is_name(c));
        let end = end.map_or(rest.len(), |n| start + n);
        let word = &rest[start..end];
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        if !matches!(word, "for" | "while" | "loop") {
            continue;
        }
        // The body starts at the first brace outside the loop's own parentheses.
        let mut depth = 0;
        let body = rest.find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            c == '{' && depth == 0
        });
        let body = body.context("a loop has no body")? + 1;
        out.push_str(&rest[..body]);
        out.push_str(GUARD);
        rest = &rest[body..];
    }
    Ok(out + rest)
}

/// Reads the background called `name` in `folder`, ready to draw. A new or changed one is tried
/// out first, which takes a moment.
pub fn load(folder: &Path, name: &str) -> Result<Arc<str>> {
    // Looks can come from anyone, so the name must stay inside the folder.
    let is_name = name.ends_with(ENDING) && !name.contains(['/', '\\', ':']);
    ensure!(is_name, "\"{name}\" isn't a background's file name");
    let source = fs::read_to_string(folder.join(name)).with_context(|| format!("no {name}"))?;
    let shader = compile(&source).with_context(|| name.to_string())?;

    let mut hasher = DefaultHasher::new();
    shader.hash(&mut hasher);
    let id = format!("{:016x}", hasher.finish());
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(CHECKED))?;
    // An agent may be checking too. Waiting for it tells its try from one that crashed, as Windows
    // unlocks what a crash leaves behind.
    file.lock()?;
    let mut known = String::new();
    file.read_to_string(&mut known)?;
    if known.lines().any(|line| line == format!("{id} good")) {
        return Ok(shader.into());
    }
    ensure!(
        !known.lines().any(|line| line == format!("{id} trying")),
        "{name} crashed Figaro, so it stays off until it's changed"
    );
    // If trying it takes Figaro down, this is what's left of it.
    rewrite(&mut file, &format!("{known}{id} trying\n"))?;
    let frame = measure(&shader);
    // Too slow or refused is an ordinary answer, and may be asked again.
    let result = match &frame {
        Ok(time) if *time <= MAX_FRAME => format!("{known}{id} good\n"),
        _ => known,
    };
    rewrite(&mut file, &result)?;
    let frame = frame.with_context(|| name.to_string())?;
    if frame > MAX_FRAME {
        bail!(
            "{name} takes {:.1} ms a frame, over the limit of {} ms",
            frame.as_secs_f64() * 1000.0,
            MAX_FRAME.as_millis()
        );
    }
    Ok(shader.into())
}

/// Replaces everything in an open file.
fn rewrite(file: &mut File, text: &str) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(text.as_bytes())
}

/// How long one frame of a shader takes, on a device apart from the window's.
pub fn measure(shader: &str) -> Result<Duration> {
    const FRAMES: u32 = 20;
    let shader = shader.to_string();
    // Errors on a headless device panic, which ends only this thread.
    let trial = thread::spawn(move || -> Result<Duration> {
        let gpu = Gpu::headless();
        let target = Offscreen::new(&gpu.device, TRIAL.0, TRIAL.1);
        let brush = Brush::new(&gpu.device, OFFSCREEN_FORMAT, &shader);
        let paint = |time| Paint {
            time,
            opacity: 1.0,
            limits: [0.0, 1.0],
            background: 0,
            accent: 0xffffff,
            colors: vec![0xff0000, 0x00ff00, 0x0000ff],
        };
        let (width, height) = (TRIAL.0 as f32, TRIAL.1 as f32);
        let mut started = Instant::now();
        for frame in 0..=FRAMES {
            brush.set(
                &gpu.queue,
                [0.0, 0.0, width, height],
                [width, height],
                (0.0, 1.0),
                true,
                &paint(frame as f32),
            );
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
                brush.draw(&mut pass);
            }
            gpu.queue.submit([encoder.finish()]);
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            // The first frame also builds the pipeline.
            if frame == 0 {
                started = Instant::now();
            }
        }
        Ok(started.elapsed() / FRAMES)
    });
    let result = trial.join();
    result.map_err(|_| anyhow!("the graphics driver refused it"))?
}

/// A background's pipeline, for one device and format.
pub struct Brush {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    binding: wgpu::BindGroup,
}

impl Brush {
    /// Builds what `compile` made.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, shader: &str) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("background"),
            source: wgpu::ShaderSource::Wgsl(shader.into()),
        });
        let target = wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("background"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("figaro_corner"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("figaro_point"),
                compilation_options: Default::default(),
                targets: &[Some(target)],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("background"),
            size: (UNIFORM * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("background"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            uniform,
            binding,
        }
    }

    /// Sets where and how to draw next, in pixels. The pair is the corners' radius, and pixels per point.
    pub fn set(
        &self,
        queue: &wgpu::Queue,
        rect: [f32; 4],
        target: [f32; 2],
        (radius, scale): (f32, f32),
        is_encoded: bool,
        paint: &Paint,
    ) {
        let rgb = |hex: u32| {
            let [_, r, g, b] = hex.to_be_bytes().map(|c| f32::from(c) / 255.0);
            [r, g, b, 1.0]
        };
        let encoded = if is_encoded { 1.0 } else { 0.0 };
        let mut data = Vec::with_capacity(UNIFORM);
        data.extend(rect);
        data.extend([target[0], target[1], radius, scale]);
        data.extend([paint.time, paint.opacity, paint.limits[0], paint.limits[1]]);
        let count = paint.colors.len().clamp(1, COLORS) as f32;
        data.extend([encoded, count, 0.0, 0.0]);
        data.extend(rgb(paint.background));
        data.extend(rgb(paint.accent));
        let colors = paint.colors.iter().copied().cycle();
        data.extend(colors.take(COLORS).flat_map(rgb));
        data.resize(UNIFORM, 1.0);
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        queue.write_buffer(&self.uniform, 0, &bytes);
    }

    /// Draws at the place set last.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.binding, &[]);
        pass.draw(0..4, 0..1);
    }
}

/// Whether a brush for `format` can draw at this place.
pub fn fits(site: &EffectSite<'_>, format: wgpu::TextureFormat) -> bool {
    !site.in_layer && site.format == format
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const PLAIN: &str = "fn paint(at: vec2f, size: vec2f, time: f32) -> vec3f {\n    return ramp(fbm(at / 90.0 + time)) + accent() * hash(at);\n}\n";

    #[test]
    fn a_background_compiles_and_a_mistake_names_its_line() {
        compile(PLAIN).unwrap();
        let error = compile(&PLAIN.replace("ramp(", "rmp(")).unwrap_err();
        assert!(error.to_string().starts_with("line 2"), "{error}");
        let error = compile("fn draw() {}").unwrap_err();
        assert!(error.to_string().contains("paint"), "{error}");
    }

    #[test]
    fn a_background_reaches_nothing_else() {
        for bad in [
            "@group(0) @binding(1) var<storage, read_write> all: array<u32>;\n",
            "var<workgroup> x: u32;\n",
            "fn reset() { figaro_steps = 0u; }\n",
        ] {
            assert!(compile(&format!("{bad}{PLAIN}")).is_err(), "{bad}");
        }
        compile(&format!(
            "// for @you, /* figaro_\n/* loop /* nested */ @ */{PLAIN}"
        ))
        .unwrap();
        for name in ["../a.wgsl", r"..\a.wgsl", "C:a.wgsl", "a.txt"] {
            let error = load(Path::new("nowhere"), name).unwrap_err();
            assert!(error.to_string().contains("isn't"), "{error}");
        }
    }

    #[test]
    fn every_loop_ends() {
        let code = "for (var i = (0); i < 9; i++) { loop { while (true) { } } } let forest = 1;";
        let guarded = guarded(code).unwrap();
        assert_eq!(guarded.matches(GUARD).count(), 3);
        assert!(guarded.contains("i++) { figaro_steps"));

        let endless = PLAIN.replace(
            "    return",
            "    var n = 0.0;\n    loop { n += 1.0; }\n    return",
        );
        let shader = compile(&endless).unwrap();
        assert!(measure(&shader).unwrap() < Duration::from_millis(500));
    }

    #[test]
    fn a_checked_background_isnt_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.wgsl"), PLAIN).unwrap();
        load(dir.path(), "a.wgsl").unwrap();
        let checked = dir.path().join(CHECKED);
        let state = fs::read_to_string(&checked).unwrap();
        assert!(state.ends_with(" good\n"), "{state}");
        fs::write(&checked, state.replace("good", "trying")).unwrap();
        let error = load(dir.path(), "a.wgsl").unwrap_err();
        assert!(error.to_string().contains("crashed"), "{error}");
        fs::write(dir.path().join("a.wgsl"), PLAIN.replace("90.0", "91.0")).unwrap();
        load(dir.path(), "a.wgsl").unwrap();
    }
    #[test]
    fn checking_at_the_same_time_isnt_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.wgsl"), PLAIN).unwrap();
        thread::scope(|scope| {
            let tries: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| load(dir.path(), "a.wgsl").map(drop)))
                .collect();
            for one in tries {
                one.join().unwrap().unwrap();
            }
        });
    }
}
