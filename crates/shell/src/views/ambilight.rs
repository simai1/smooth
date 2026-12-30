//! Soft, moving pools of light sampled from the current album cover.
use crate::state::State;
use smooth_compose::{glass::span, Bitmap, Gfx, Layer};
use smooth_core::color::{rgb, Color};
use std::rc::Rc;
use std::time::Duration;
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

fn liquid([a, b]: [Color; 2], frames: u32, dark: bool, tide: Option<Tide>) -> Rc<Bitmap> {
    use std::f32::consts::TAU;
    let height = frames * (HEIGHT + 2);
    let mut pixels = Vec::with_capacity((WIDTH * height * 4) as usize);
    let gain = BRIGHTNESS * if dark { 1.0 } else { 0.78 };
    for frame in 0..frames {
        let t = frame as f32 * TAU / frames as f32;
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
    Bitmap::new(WIDTH, height, pixels)
}

// Both effects use vertically stacked frames with a guard row on each side.
fn play(gfx: &Gfx, light: &Layer, frames: u32, rows: u32, sy: f32, seconds: f32) -> Result<()> {
    light.brush().SetOffset(Vector2 { X: 0.0, Y: -sy })?;
    if frames > 1 {
        let c = &gfx.compositor;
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
        play(gfx, &light, frames, SIDE, k, 9.0)?;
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
    banded: bool,
}

impl Glow {
    pub fn matches(&self, style: Style, cover: &Rc<Bitmap>) -> bool {
        self.style == style && Rc::ptr_eq(&self.cover, cover)
    }

    pub fn new(gfx: &Rc<Gfx>, style: Style, cover: &Rc<Bitmap>, accent: Option<Color>) -> Result<Self> {
        let c = &gfx.compositor;
        let (w, h) = style.size;
        let frames = if style.moving { FRAMES } else { 1 };
        let palette = colours(cover, accent);
        let image = liquid(palette, frames, style.dark, None);
        let light = gfx.layer()?;
        light.paint(image.w as f32, image.h as f32, 1.0, |p| p.image(&image, p.area(), 0.0, 1.0))?;
        let sy = h / HEIGHT as f32;
        light.brush().SetScale(Vector2 { X: w / WIDTH as f32, Y: sy })?;
        play(gfx, &light, frames, HEIGHT, sy, std::f32::consts::TAU / 0.48)?;
        let mask = gfx.layer()?;
        mask.paint(w, h, 1.0, |p| p.fill(p.area(), 0.0, Color::WHITE))?;
        let brush = c.CreateMaskBrush()?;
        brush.SetSource(light.brush())?;
        brush.SetMask(mask.brush())?;
        let visual = c.CreateSpriteVisual()?;
        visual.SetSize(Vector2 { X: w, Y: h })?;
        visual.SetBrush(&brush)?;
        Ok(Self { visual, style, cover: cover.clone(), light, palette, tide: None, mask, banded: false })
    }

    // Separate islands are already clipped to the user's configured glass radius.
    pub fn set_banded(&mut self, banded: bool, placement: Option<(smooth_core::Rect, smooth_core::Rect)>) -> Result<()> {
        let tide = placement.map(|(bar, band)| Tide::placement(bar, band));
        if self.banded == banded && self.tide == tide {
            return Ok(());
        }
        let (width, h) = self.style.size;
        let spill = if tide.is_some() { (width * SPILL).round() } else { 0.0 };
        let w = width + spill * 2.0;
        if self.tide != tide {
            let frames = if self.style.moving { FRAMES } else { 1 };
            let image = liquid(self.palette, frames, self.style.dark, tide);
            self.light.paint(image.w as f32, image.h as f32, 1.0, |p| p.image(&image, p.area(), 0.0, 1.0))?;
            self.light.brush().SetScale(Vector2 { X: w / WIDTH as f32, Y: h / HEIGHT as f32 })?;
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
        self.banded = banded;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::{state, Easel};
    use smooth_core::config::{Animations, Saving};

    #[test]
    fn tide_reaches_the_screen_and_fades_on_free_sides() {
        use smooth_core::rect;
        let screen = rect(0.0, 1007.0, 1920.0, 73.0);
        for (x, side) in [(10.0, Tide::Left), (846.0, Tide::Middle), (1682.0, Tide::Right)] {
            assert_eq!(Tide::placement(rect(x, 1014.0, 228.0, 58.0), screen), side);
            let image = liquid([Color::WHITE, Color::WHITE], 1, true, Some(side));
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
        let mut glow = Glow::new(&easel.gfx, style, &cover, Some(red)).unwrap();
        for banded in [false, true, true, false] {
            let placement = banded.then_some((smooth_core::rect(10.0, 0.0, 228.0, 58.0), smooth_core::rect(0.0, 0.0, 1920.0, 73.0)));
            glow.set_banded(banded, placement).unwrap();
            assert_eq!(glow.visual.Size().unwrap().X, if banded { 310.0 } else { 228.0 });
            assert_eq!(glow.banded, banded);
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
