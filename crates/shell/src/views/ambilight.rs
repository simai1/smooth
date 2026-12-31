//! Soft, moving pools of light sampled from the current album cover.
use crate::state::State;
use smooth_compose::{glass::span, Bitmap, Gfx, Layer};
use smooth_core::color::{rgb, Color};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{h, Result};
use windows::UI::Composition::{AnimationIterationBehavior, SpriteVisual};
use windows_numerics::{Vector2, Vector3};

/// Sample the cover once, weighting colours away from the main accent so that
/// a small contrasting detail is not lost in the average.
fn colours(cover: &Bitmap, accent: Option<Color>) -> [Color; 2] {
    let Some(main) = accent else { return [rgb(0x55565a), rgb(0xb9babe)] };
    let hue = main.hsl().0;
    let mut samples = Vec::new();
    let step = (cover.bgra.len() / (4 * 4096)).max(1);
    for p in cover.bgra.as_chunks::<4>().0.iter().step_by(step) {
        if p[3] < 160 {
            continue;
        }
        let c = Color { r: p[2] as f32 / 255.0, g: p[1] as f32 / 255.0, b: p[0] as f32 / 255.0, a: 1.0 };
        let distance = (hue - c.hsl().0).abs();
        if (35.0..325.0).contains(&distance) {
            samples.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    let second = smooth_core::color::accent(&samples).unwrap_or_else(|| main.mix(Color::BLACK, 0.55));
    [main, second]
}

// The light is deliberately low frequency. Bake one loop at low resolution so
// the compositor can run it without waking the shell. Pad each frame for filtering.
const WIDTH: u32 = 64;
const HEIGHT: u32 = 16;
const FRAMES: u32 = 216;
const LOOP: f32 = std::f32::consts::TAU / 0.48;
const SWEEP: u32 = 99;
const SECONDS: f32 = 1.65;
const STRIDE: usize = (WIDTH * (HEIGHT + 2) * 4) as usize;
const BRIGHTNESS: f32 = 1.10;

// The last part of the tail is almost transparent over the next icon.
const SPILL: f32 = 0.18;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tide {
    Left,
    Middle,
    Right,
}

impl Tide {
    fn placement(bar: smooth_core::Rect, band: smooth_core::Rect) -> Self {
        let margin = bar.h * smooth_core::config::Bar::DISTANCE_MAX / super::bar::PILL_H + 1.0;
        if bar.x - band.x <= margin {
            Self::Left
        } else if band.right() - bar.right() <= margin {
            Self::Right
        } else {
            Self::Middle
        }
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

// Sample premultiplied light at a moving point, excluding the guard rows.
fn sample(frame: &[u8], x: f32, y: f32) -> [f32; 4] {
    let x = (x * WIDTH as f32 - 0.5).clamp(0.0, (WIDTH - 1) as f32);
    let y = (y * HEIGHT as f32 + 0.5).clamp(1.0, HEIGHT as f32);
    let i = (y as usize * WIDTH as usize + x as usize) * 4;
    let j = i + if x as u32 == WIDTH - 1 { 0 } else { 4 };
    let line = WIDTH as usize * 4;
    std::array::from_fn(|k| {
        let lerp = |a: usize, b: usize| (1.0 - x.fract()) * frame[a + k] as f32 + x.fract() * frame[b + k] as f32;
        lerp(i, j) * (1.0 - y.fract()) + lerp(i + line, j + line) * y.fract()
    })
}

// A moving vortex pulls the two pools around opposite sides of its centre.
// Transport the actual images so a skip starts with the last visible mixture.
fn vortex(pixels: &mut [u8], old: &[u8], new: &[u8], progress: f32, tide: Option<Tide>) {
    let p = smooth(progress);
    let q = 1.0 - p;
    let spin = (std::f32::consts::PI * p).sin();
    let center = 0.26 + 0.50 * p;
    let spill = if tide.is_some() { SPILL } else { 0.0 };
    let scale = 1.0 + 2.0 * spill;
    let orient = |x: f32| if tide == Some(Tide::Right) { 1.0 - x } else { x };
    let pool = |x: f32, y: f32| (-x * x - y * y).exp();
    for row in 0..HEIGHT + 2 {
        let y = (row.clamp(1, HEIGHT) as f32 - 0.5) / HEIGHT as f32;
        for col in 0..WIDTH {
            let x = orient((col as f32 + 0.5) / WIDTH as f32) * scale - spill;
            let dx = (x - center) * 2.85;
            let dy = y - 0.5;
            let angle = 2.65 * spin * (-2.6 * (dx * dx + dy * dy)).exp();
            let (sin, cos) = angle.sin_cos();
            let u = center + (dx * cos - dy * sin) / 2.85;
            let v = 0.5 + dy * cos + dx * sin;
            let flow = |frame: &[u8], shift: f32, lift: f32| {
                let x = orient((u + shift + spill) / scale);
                sample(frame, x, v + lift * spin)
            };
            let a = flow(old, -0.54 * p, 0.18 - 0.26 * v);
            let b = flow(new, 0.54 * q, 0.86 * v - 0.36);
            // Separate lobes curl above and below the moving core.
            let eddy = |height| 0.72 * spin * pool((u - 0.43 - 0.28 * p) / 0.23, (v - height) / 0.43);
            let weight = |distance: f32, high: f32, low: f32, height| {
                0.78 * pool((u - 0.19 - distance) / 0.43, (v - 0.28 - high * spin) / 0.70) + 0.94 * pool((u - 0.60 - distance) / 0.34, (v - 0.77 - low * spin) / 0.58) + eddy(height)
            };
            // Keep the two streams distinct as they wrap around one another.
            let curl = spin * ((u - center) * 7.0).tanh() * 0.82;
            let outgoing = smooth((1.0 - progress) * 2.1) * weight(0.73 * p, -0.18, 0.08, 0.88) * (1.0 + curl);
            let incoming = smooth(progress * 2.7) * weight(-0.73 * q, 0.36, -0.50, 0.14) * (1.0 - curl);
            let mix = incoming / (outgoing + incoming).max(f32::EPSILON);
            let i = ((row * WIDTH + col) * 4) as usize;
            // Keep the free edge anchored even as bright pixels flow towards it.
            let far = if tide == Some(Tide::Middle) { (x - 0.5).abs() + 0.5 } else { x };
            let fade = if tide.is_some() { smooth((1.0 + SPILL - far) / 0.38) } else { 1.0 };
            let alpha = (a[3] * (1.0 - mix) + b[3] * mix).max(0.001);
            let gain = (1.0 + 0.20 * spin).min(255.0 * fade / alpha);
            for k in 0..4 {
                pixels[i + k] = ((a[k] * (1.0 - mix) + b[k] * mix) * gain).round() as u8;
            }
        }
    }
}

fn append_frame(pixels: &mut Vec<u8>, [a, b]: [Color; 2], dark: bool, tide: Option<Tide>, frame: u32) {
    use std::f32::consts::TAU;
    let gain = BRIGHTNESS * if dark { 1.0 } else { 0.78 };
    let t = frame as f32 * TAU / FRAMES as f32;
    let (sin, cos) = t.sin_cos();
    // Ease the second orbit so both end exactly where they started.
    let bx = 0.71 - 0.19 * (t - 0.2 * sin).sin();
    for row in 0..HEIGHT + 2 {
        let y = (row.clamp(1, HEIGHT) as f32 - 0.5) / HEIGHT as f32;
        for col in 0..WIDTH {
            let mut x = (col as f32 + 0.5) / WIDTH as f32;
            if let Some(side) = tide {
                x = x * (1.0 + 2.0 * SPILL) - SPILL;
                if side == Tide::Right {
                    x = 1.0 - x;
                }
            }
            let u = x + 0.08 * (4.0 * y + t + x * TAU).sin();
            let z = y + 0.18 * (x * TAU - t).cos();
            let pool = |dx: f32, dy: f32| (-dx * dx - dy * dy).exp();
            let mut left = 0.57 * pool((u - 0.37 - 0.21 * cos) / 0.30, (z - 0.25 - 0.29 * sin) / 0.62);
            let mut right = 0.55 * pool((u - bx) / 0.34, (z - 0.70 - 0.23 * cos) / 0.65);
            let mut fade = 1.0;
            if let Some(side) = tide {
                let far = if side == Tide::Middle { (x - 0.5).abs() + 0.5 } else { x };
                let crest = 0.21 * pool((far - 0.78) / 0.34, (y - 0.82) / 0.32);
                let tail = 0.59 * pool((far - 0.90 - 0.07 * sin) / 0.32, (y - 1.01 + 0.12 * (5.0 * x - t).cos()) / 0.37);
                if side != Tide::Middle {
                    left += 0.46 * pool(x / 0.27, 0.0) * (0.91 + 0.09 * (t + 3.0 * y).cos());
                }
                left += crest * 0.23 + tail * 0.85;
                right += crest * 0.87 + tail * 0.15;
                let k = ((1.0 + SPILL - far) / 0.38).clamp(0.0, 1.0);
                fade = k * k * (3.0 - 2.0 * k);
            }
            let color = a.mix(b, right / (left + right).max(f32::EPSILON));
            let alpha = (gain * (left + right)).min(0.89) * fade * 255.0;
            pixels.extend_from_slice(&[(color.b * alpha) as u8, (color.g * alpha) as u8, (color.r * alpha) as u8, alpha as u8]);
        }
    }
}

fn liquid(palette: [Color; 2], frames: u32, dark: bool, tide: Option<Tide>, previous: Option<&[u8]>) -> Rc<Bitmap> {
    let height = (frames + if previous.is_some() { SWEEP } else { 0 }) * (HEIGHT + 2);
    let mut pixels = Vec::with_capacity((WIDTH * height * 4) as usize);
    for frame in 0..frames {
        append_frame(&mut pixels, palette, dark, tide, frame);
    }
    if let Some(old) = previous {
        let start = pixels.len();
        pixels.resize(start + SWEEP as usize * STRIDE, 0);
        let (cycle, intro) = pixels.split_at_mut(start);
        for (i, dst) in intro.as_chunks_mut::<STRIDE>().0.iter_mut().enumerate() {
            let progress = i as f32 / SWEEP as f32;
            vortex(dst, old, cycle, progress, tide);
        }
    }
    Bitmap::new(WIDTH, height, pixels)
}

// Both effects use vertically stacked frames with a guard row on each side.
fn play(light: &Layer, frames: u32, rows: u32, sy: f32, seconds: f32) -> Result<()> {
    light.brush().StopAnimation(h!("Offset.Y"))?;
    light.brush().SetOffset(Vector2 { X: 0.0, Y: -sy })?;
    if frames > 1 {
        let c = light.brush().Compositor()?;
        let drift = c.CreateScalarKeyFrameAnimation()?;
        drift.InsertKeyFrame(0.0, -sy)?;
        let step = c.CreateStepEasingFunctionWithStepCount(frames as i32 - 1)?;
        let last = -sy * ((frames - 1) * (rows + 2) + 1) as f32;
        drift.InsertKeyFrameWithEasingFunction(1.0 - 1.0 / frames as f32, last, &step)?;
        drift.InsertKeyFrame(1.0, last)?;
        drift.SetDuration(span(Duration::from_secs_f32(seconds)))?;
        drift.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        light.brush().StartAnimation(h!("Offset.Y"), &drift)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub struct Ring {
    pub area: smooth_core::Rect,
    pub radius: f32,
    pub width: f32,
    pub offset: f32,
    pub span: f32,
    pub moving: bool,
}

pub struct RingLight {
    pub ring: Ring,
    pub scale: f32,
    pub visual: SpriteVisual,
    _layers: [Layer; 2],
}

impl Ring {
    pub fn build(self, gfx: &Rc<Gfx>, scale: f32) -> Result<RingLight> {
        use std::f32::consts::TAU;
        const SIDE: u32 = 24;
        let c = &gfx.compositor;
        let frames = if self.moving { 144 } else { 1 };
        let height = (SIDE + 2) * frames;
        let mut pixels = Vec::with_capacity((height * SIDE * 4) as usize);
        let colors = [rgb(0x4285f4), rgb(0x34a853), rgb(0xfbbc05), rgb(0xea4335)];
        // The colours flow through the arc. Its ends stay fixed at the session limit.
        for frame in 0..frames {
            let time = TAU * frame as f32 / frames as f32;
            for y in 0..SIDE + 2 {
                let v = y.clamp(1, SIDE) as f32 - 0.5 - SIDE as f32 / 2.0;
                for x in 0..SIDE {
                    let u = x as f32 + 0.5 - SIDE as f32 / 2.0;
                    let a = u.atan2(-v);
                    let ripple = (2.0 * a + time + 0.24 * u.hypot(v)).sin();
                    let at = ((a - time + 0.25 * ripple) / TAU * 4.0 - 0.5).rem_euclid(4.0);
                    let index = at as usize % 4;
                    let f = at.fract();
                    let col = colors[index].mix(colors[(index + 1) % 4], f * f * (3.0 - 2.0 * f)).mix(Color::WHITE, 0.12 * (1.0 + ripple));
                    pixels.extend_from_slice(&[(col.b * 255.0) as u8, (col.g * 255.0) as u8, (col.r * 255.0) as u8, 255]);
                }
            }
        }
        let image = Bitmap::new(SIDE, height, pixels);
        let light = gfx.layer()?;
        light.paint(SIDE as f32, height as f32, 1.0, |p| p.image(&image, p.area(), 0.0, 1.0))?;
        let size = self.area.w * scale;
        let k = size / SIDE as f32;
        light.brush().SetScale(Vector2 { X: k, Y: k })?;
        play(&light, frames, SIDE, k, 9.0)?;
        let mask = gfx.layer()?;
        mask.paint(self.area.w, self.area.h, scale, |p| {
            let mid = self.area.w / 2.0;
            p.arc(mid, mid, self.radius, self.width, self.offset, self.offset + self.span, Color::WHITE);
        })?;
        let brush = c.CreateMaskBrush()?;
        brush.SetSource(light.brush())?;
        brush.SetMask(mask.brush())?;
        let visual = c.CreateSpriteVisual()?;
        visual.SetSize(Vector2 { X: size, Y: size })?;
        visual.SetOffset(Vector3 { X: self.area.x * scale, Y: self.area.y * scale, Z: 0.0 })?;
        visual.SetBrush(&brush)?;
        Ok(RingLight { ring: self, scale, visual, _layers: [light, mask] })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Style {
    size: (f32, f32),
    dark: bool,
    moving: bool,
}

impl Style {
    pub fn for_music(st: &State, size: (f32, f32)) -> Option<Self> {
        if !st.cfg.look.album_colour || st.pal.edge.is_some() || st.cover.is_none() {
            return None;
        }
        Some(Self { size, dark: st.pal.dark, moving: st.moves() && !st.saving() && st.track.as_ref()?.playing })
    }
}

pub struct Glow {
    pub visual: SpriteVisual,
    style: Style,
    cover: Rc<Bitmap>,
    light: Layer,
    palette: [Color; 2],
    tide: Option<Tide>,
    mask: Layer,
    banded: Option<bool>,
    started: Instant,
    // The compositor owns the atlas. Only a running transition needs its source frame.
    sweep: Option<(u32, Vec<u8>)>,
}

impl Glow {
    #[cfg(test)]
    pub fn has_wave(&self) -> bool {
        self.sweep.is_some()
    }

    pub fn matches(&self, style: Style, cover: &Rc<Bitmap>) -> bool {
        self.style == style && Rc::ptr_eq(&self.cover, cover)
    }

    // Reconstruct just the visible frame when a new track arrives, even mid-sweep.
    fn frame(&self, elapsed: f32) -> Vec<u8> {
        let index = if self.sweep.is_none() && self.style.moving { ((elapsed / LOOP).fract() * FRAMES as f32) as u32 } else { 0 };
        let mut pixels = Vec::with_capacity(STRIDE);
        append_frame(&mut pixels, self.palette, self.style.dark, self.tide, index);
        if let Some((frame, old)) = &self.sweep {
            let mut mixed = vec![0; STRIDE];
            vortex(&mut mixed, old, &pixels, *frame as f32 / SWEEP as f32, self.tide);
            return mixed;
        }
        pixels
    }

    pub fn new(gfx: &Rc<Gfx>, style: Style, cover: &Rc<Bitmap>, accent: Option<Color>, old: Option<&Self>) -> Result<Self> {
        let c = &gfx.compositor;
        let palette = colours(cover, accent);
        let light = gfx.layer()?;
        let mask = gfx.layer()?;
        let brush = c.CreateMaskBrush()?;
        brush.SetSource(light.brush())?;
        brush.SetMask(mask.brush())?;
        let visual = c.CreateSpriteVisual()?;
        visual.SetBrush(&brush)?;
        let mut glow = Self { visual, style, cover: cover.clone(), light, palette, tide: None, mask, banded: None, started: Instant::now(), sweep: None };
        let previous = old.filter(|g| style.moving && !Rc::ptr_eq(&g.cover, cover)).map(|g| g.frame(g.started.elapsed().as_secs_f32()));
        glow.paint(old.and_then(|g| g.banded).unwrap_or(false), old.and_then(|g| g.tide), previous)?;
        Ok(glow)
    }

    fn show_frame(&mut self, frame: u32) -> Result<()> {
        let row = (FRAMES + frame) * (HEIGHT + 2) + 1;
        self.light.brush().SetOffset(Vector2 { X: 0.0, Y: -(row as f32) * (self.style.size.1 / HEIGHT as f32) })?;
        if let Some((current, _)) = &mut self.sweep {
            *current = frame;
        }
        Ok(())
    }

    // Drive only the one-shot reveal from the shell clock. When it reaches
    // the first frame of the new palette, hand the steady loop back to Windows.
    pub fn tick(&mut self, now: Instant) -> Result<Option<Instant>> {
        let Some((last, _)) = self.sweep else { return Ok(None) };
        let step = Duration::from_secs_f32(SECONDS / SWEEP as f32);
        let frame = (now.saturating_duration_since(self.started).as_nanos() / step.as_nanos()) as u32;
        if frame >= SWEEP {
            self.sweep = None;
            self.started = now;
            play(&self.light, FRAMES, HEIGHT, self.style.size.1 / HEIGHT as f32, LOOP)?;
            return Ok(None);
        }
        if last != frame {
            self.show_frame(frame)?;
        }
        Ok(Some(self.started + step * (frame + 1)))
    }

    // Separate islands are already clipped to the user's configured glass radius.
    pub fn set_banded(&mut self, banded: bool, placement: Option<(smooth_core::Rect, smooth_core::Rect)>) -> Result<()> {
        let tide = placement.map(|(bar, band)| Tide::placement(bar, band));
        if self.banded == Some(banded) && self.tide == tide {
            return Ok(());
        }
        self.paint(banded, tide, None)
    }

    fn paint(&mut self, banded: bool, tide: Option<Tide>, previous: Option<Vec<u8>>) -> Result<()> {
        let (width, h) = self.style.size;
        let spill = if tide.is_some() { (width * SPILL).round() } else { 0.0 };
        let w = width + spill * 2.0;
        if self.banded.is_none() || self.tide != tide {
            let frames = if self.style.moving { FRAMES } else { 1 };
            let image = liquid(self.palette, frames, self.style.dark, tide, previous.as_deref());
            self.light.paint(image.w as f32, image.h as f32, 1.0, |p| p.image(&image, p.area(), 0.0, 1.0))?;
            self.light.brush().SetScale(Vector2 { X: w / WIDTH as f32, Y: h / HEIGHT as f32 })?;
            self.sweep = previous.map(|pixels| (0, pixels));
            if self.sweep.is_some() {
                self.show_frame(0)?;
            } else {
                play(&self.light, frames, HEIGHT, h / HEIGHT as f32, LOOP)?;
            }
            self.started = Instant::now();
            self.visual.SetSize(Vector2 { X: w, Y: h })?;
            self.visual.SetOffset(Vector3 { X: -spill, Y: 0.0, Z: 0.0 })?;
            self.tide = tide;
        }
        self.mask.paint(w, h, 1.0, |p| {
            if banded && tide.is_none() {
                let fade = super::bar::band_mask(w as u32, h as u32);
                p.image(&fade, p.area(), 0.0, 1.0);
            } else {
                p.fill(p.area(), 0.0, Color::WHITE);
            }
        })?;
        self.banded = Some(banded);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::{state, Easel};
    use smooth_core::config::{Animations, Saving};

    #[test]
    fn vortex_wraps_the_previous_light_around_the_new_one() {
        let old = [0, 0, 180, 180].repeat(STRIDE / 4);
        let new = [180, 0, 0, 180].repeat(STRIDE / 4);
        let mut frame = vec![0; STRIDE];
        for (progress, expected) in [(0.0, &old), (1.0, &new)] {
            vortex(&mut frame, &old, &new, progress, None);
            assert_eq!(&frame, expected);
        }
        vortex(&mut frame, &old, &new, 0.5, None);
        let blue = |x: usize, y: usize| frame[(y * WIDTH as usize + x) * 4];
        assert!(blue(4, 8) > 160 && blue(59, 8) < 15);
        // The middle folds back against the direction of travel.
        assert!((14..48).any(|x| blue(x + 6, 8) > blue(x, 8) + 30));
        for side in [Tide::Left, Tide::Middle, Tide::Right] {
            vortex(&mut frame, &old, &new, 0.5, Some(side));
            for row in frame.as_chunks::<{ WIDTH as usize * 4 }>().0 {
                assert_eq!(row[3] > 10, side == Tide::Left);
                assert_eq!(row[row.len() - 1] > 10, side == Tide::Right);
            }
        }
    }

    #[test]
    fn skipping_again_continues_the_mixed_frame_and_never_replays_it() {
        let easel = Easel::new();
        let cover = || Bitmap::new(1, 1, vec![255; 4]);
        let style = Style { size: (228.0, 58.0), dark: true, moving: true };
        let mut a = Glow::new(&easel.gfx, style, &cover(), Some(rgb(0xff0044)), None).unwrap();
        let band = smooth_core::rect(0.0, 1007.0, 1920.0, 73.0);
        a.set_banded(true, Some((smooth_core::rect(10.0, 1014.0, 228.0, 58.0), band))).unwrap();
        let mut b = Glow::new(&easel.gfx, style, &cover(), Some(rgb(0x0044ff)), Some(&a)).unwrap();
        b.tick(b.started + Duration::from_millis(400)).unwrap();
        let (index, source) = b.sweep.as_ref().unwrap();
        assert_eq!(source.len(), STRIDE);
        let atlas = liquid(b.palette, FRAMES, style.dark, b.tide, Some(source));
        let start = (FRAMES + index) as usize * STRIDE;
        assert_eq!(b.frame(0.4), &atlas.bgra[start..start + STRIDE]);
        let mut c = Glow::new(&easel.gfx, style, &cover(), Some(rgb(0x00ff44)), Some(&b)).unwrap();
        assert_eq!(b.frame(0.4), c.frame(0.0));
        assert_eq!(c.tide, Some(Tide::Left));
        assert_eq!(c.visual.Size().unwrap().X, 310.0);
        let mut now = c.started;
        for i in 0..SWEEP {
            let next = c.tick(now).unwrap().unwrap();
            let offset = c.light.brush().Offset().unwrap();
            let row = (-offset.Y / c.light.brush().Scale().unwrap().Y).round() as u32;
            assert_eq!(row, (FRAMES + i) * (HEIGHT + 2) + 1);
            assert!(next > now);
            now = next;
        }
        assert!(c.tick(now).unwrap().is_none());
        assert!(c.sweep.is_none());
        let cycle = liquid(c.palette, FRAMES, style.dark, c.tide, None);
        for i in 0..FRAMES as usize {
            let elapsed = (i as f32 + 0.5) * LOOP / FRAMES as f32;
            assert_eq!(c.frame(elapsed), &cycle.bgra[i * STRIDE..(i + 1) * STRIDE]);
        }
        assert_eq!(c.frame(LOOP), c.frame(0.0));
        let still = Glow::new(&easel.gfx, Style { moving: false, ..style }, &cover(), None, Some(&c)).unwrap();
        assert!(still.sweep.is_none());
        assert_eq!(still.frame(0.4), still.frame(0.0));
    }

    #[test]
    fn tide_reaches_the_screen_and_fades_on_free_sides() {
        use smooth_core::rect;
        let screen = rect(0.0, 1007.0, 1920.0, 73.0);
        for (x, side) in [(10.0, Tide::Left), (846.0, Tide::Middle), (1682.0, Tide::Right)] {
            assert_eq!(Tide::placement(rect(x, 1014.0, 228.0, 58.0), screen), side);
            let image = liquid([Color::WHITE, Color::WHITE], 1, true, Some(side), None);
            let alpha = |col: u32| image.bgra[((HEIGHT * WIDTH + col) * 4 + 3) as usize];
            assert_eq!(alpha(0) > 10, side == Tide::Left);
            assert_eq!(alpha(WIDTH - 1) > 10, side == Tide::Right);
            assert!(alpha(WIDTH - 9) > 10);
        }
    }

    #[test]
    fn music_uses_cover_colours_in_both_panel_modes() {
        let easel = Easel::new();
        let pixels = vec![0, 0, 255, 255, 255, 0, 0, 255];
        let cover = Bitmap::new(2, 1, pixels.clone());
        let red = rgb(0xff0000);
        let [first, second] = colours(&cover, Some(red));
        assert_eq!(first, red);
        assert!(second.b > second.r);
        let mut st = state();
        let size = (228.0, 58.0);
        st.track = Some(crate::state::tests::track("player", true));
        assert!(Style::for_music(&st, size).is_none());
        st.cover = Some((smooth_platform::image::Pixels { w: 2, h: 1, bgra: pixels }.into(), cover.clone(), Some(red)));
        let style = Style::for_music(&st, size).unwrap();
        assert!(style.moving);
        let mut glow = Glow::new(&easel.gfx, style, &cover, Some(red), None).unwrap();
        for banded in [false, true, true, false] {
            let placement = banded.then_some((smooth_core::rect(10.0, 0.0, 228.0, 58.0), smooth_core::rect(0.0, 0.0, 1920.0, 73.0)));
            glow.set_banded(banded, placement).unwrap();
            assert_eq!(glow.visual.Size().unwrap().X, if banded { 310.0 } else { 228.0 });
            assert_eq!(glow.banded, Some(banded));
            assert!(glow.matches(style, &cover));
        }
        assert!(!glow.matches(style, &Bitmap::new(1, 1, vec![255; 4])));
        st.cfg.look.saving = Saving::Always;
        assert!(!Style::for_music(&st, size).unwrap().moving);
        st.cfg.look.saving = Saving::Never;
        st.cfg.look.animations = Animations::Off;
        assert!(!Style::for_music(&st, size).unwrap().moving);
        st.cfg.look.animations = Animations::On;
        st.track.as_mut().unwrap().playing = false;
        assert!(!Style::for_music(&st, size).unwrap().moving);
        st.cfg.look.album_colour = false;
        assert!(Style::for_music(&st, size).is_none());
    }
}
