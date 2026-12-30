//! The weather behind the clock. Paint seamless strips once and let Windows move them.
use super::bar::band_mask;
use smooth_compose::{glass::span, Gfx, Layer, Painter};
use smooth_core::color::{rgb, Color};
use smooth_core::feeds::Sky;
use smooth_core::{rect, Rect};
use std::rc::Rc;
use std::time::Duration;
use windows::core::{h, Result};
use windows::UI::Composition::{AnimationIterationBehavior, ContainerVisual};
use windows_numerics::{Vector2, Vector3};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scene {
    pub sky: Sky,
    pub day: bool,
    pub dark: bool,
    pub animate: bool,
}

pub struct Backdrop {
    pub visual: ContainerVisual,
    mask: Layer,
    banded: bool,
    _layers: Vec<Layer>,
}

fn paint_mask(mask: &Layer, r: Rect, banded: bool) -> Result<()> {
    let k = r.h / 40.0;
    let w = r.w / k;
    if !banded {
        return mask.paint(w, 40.0, k, |p| {
            let white = Color::WHITE;
            let edge = (20.0 / w).min(0.4);
            p.fill_gradient(p.area(), 0.0, &[(0.0, white.alpha(0.0)), (edge, white), (1.0 - edge, white), (1.0, white.alpha(0.0))], true);
        });
    }
    let image = band_mask(r.w as u32, r.h as u32);
    mask.paint(r.w, r.h, 1.0, |p| p.image(&image, p.area(), 0.0, 1.0))
}

impl Backdrop {
    pub fn set_banded(&mut self, r: Rect, banded: bool) -> Result<()> {
        if self.banded != banded {
            paint_mask(&self.mask, r, banded)?;
            self.visual.SetScale(Vector3 { X: if banded { 1.2 } else { 1.0 }, Y: 1.0, Z: 1.0 })?;
            self.banded = banded;
        }
        Ok(())
    }
}

impl Scene {
    fn base(self, p: &Painter) {
        use Sky::*;
        let (top, bottom) = match (self.sky, self.day) {
            (Clear, true) => (0x246ca8, 0xd6833f),
            (Partly, true) => (0x326b9e, 0x876f64),
            (Clear | Partly, false) => (0x141d45, 0x414781),
            (Cloudy, _) => (0x384867, 0x60748b),
            (Fog, _) => (0x354752, 0x687f85),
            (Rain, _) => (0x1e354c, 0x356780),
            (Snow, _) => (0x46587a, 0x7695ac),
            (Storm, _) => (0x312c52, 0x625281),
        };
        let tint = |hex| {
            let shade = if self.day { 0.0 } else { 0.38 };
            let c = rgb(hex).mix(Color::BLACK, shade);
            if self.dark {
                c.alpha(0.74)
            } else {
                c.mix(Color::WHITE, 0.62).alpha(0.85)
            }
        };
        let a = p.area();
        p.fill_gradient(a, 0.0, &[(0.0, tint(top)), (1.0, tint(bottom))], false);
        if matches!(self.sky, Clear | Partly) {
            let (x, y) = (12.0, 7.0);
            let light = rgb(if self.day { 0xffce73 } else { 0xdfeaff });
            for n in 1..=16 {
                p.circle(x, y, 4.0 + n as f32 * 1.5, light.alpha(if self.day { 0.04 } else { 0.018 }));
            }
            p.circle(x, y, 4.5, light.alpha(0.94));
            if !self.day {
                p.circle(x + 2.0, y - 1.4, 3.9, tint(top).alpha(1.0));
            }
        }
        if self.sky == Fog {
            for (at, y, r) in [(0.17, 27.2, 2.4), (0.24, 25.6, 1.2), (0.82, 22.8, 1.6), (0.88, 24.4, 0.8)] {
                halo(p, at * a.w, y, 5.5 * r, rgb(0xffb35e), 0.55);
                halo(p, at * a.w, y, r, rgb(0xffe7ac), 2.6);
            }
        }
    }

    fn drift(self, p: &Painter, w: f32) {
        use Sky::*;
        let light = if self.dark { Color::WHITE } else { rgb(0x314772) };
        // Include the neighbours so that clouds spanning a tile boundary remain whole.
        for tile in -1..=2 {
            let x = tile as f32 * w;
            match self.sky {
                Clear => {
                    for i in (0..21).step_by(4) {
                        let x = x + w * ((i * 37) % 97) as f32 / 97.0;
                        let sun = rgb(0xffda98);
                        p.fill_gradient(rect(x, 0.0, 15.0, 40.0), 0.0, &[(0.0, sun.alpha(0.0)), (0.5, sun.alpha(0.09)), (1.0, sun.alpha(0.0))], true);
                    }
                }
                _ => {
                    let opacity = match self.sky {
                        Cloudy => 0.032,
                        Partly => 0.027,
                        _ => 0.017,
                    };
                    for (at, y, size) in [(0.16, 37.0, 1.0), (0.76, 3.0, 0.85), (0.93, 42.0, 0.75)] {
                        if self.sky == Partly && at > 0.5 {
                            continue;
                        }
                        for (dx, dy, r) in [(-14.0, 1.0, 9.0), (0.0, -3.0, 14.0), (15.0, 2.0, 10.0)] {
                            for n in 0..9 {
                                p.circle(x + at * w + dx * size, y + dy * size, (r + n as f32 - 4.0) * size, light.alpha(opacity));
                            }
                        }
                    }
                }
            }
        }
    }

    fn fall(self, p: &Painter) {
        let snow = self.sky == Sky::Snow;
        let ink = if self.dark { rgb(0xe2f4ff) } else { rgb(0x20385a) };
        for i in 0..38 {
            let x = (i as f32 + 0.5) * p.area().w / 38.0;
            let y = ((i * i * 11 + i * 23 + 3) % 101) as f32 / 101.0 * 40.0;
            let c = ink.alpha(0.18 + (i % 5) as f32 * 0.083);
            for y in [y - 40.0, y, y + 40.0, y + 80.0] {
                if snow {
                    p.circle(x, y, 0.5 + (i % 3) as f32 * 0.36, c);
                } else {
                    let h = 3.0 + (i % 5) as f32;
                    let drop = vec![(x, y), (x + 0.65, y), (x - 1.0, y + h), (x - 1.65, y + h)];
                    p.contours(&[drop], p.area(), c);
                }
            }
        }
    }

    pub fn build(self, gfx: &Rc<Gfx>, r: Rect) -> Result<Backdrop> {
        let c = &gfx.compositor;
        let visual = c.CreateContainerVisual()?;
        visual.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
        visual.SetCenterPoint(Vector3 { X: r.w / 2.0, Y: 0.0, Z: 0.0 })?;
        let size = Vector2 { X: r.w, Y: r.h };
        visual.SetSize(size)?;
        // Keep enough detail when the shared strip stretches the clock in both axes.
        let k = 2.0 * r.h / 40.0;
        let w = 40.0 * r.w / r.h;
        let mask = gfx.layer()?;
        paint_mask(&mask, r, false)?;
        let mut layers = vec![];
        use Effect::*;
        let effects: &[Effect] = match self.sky {
            Sky::Clear if !self.day => &[Base, Stars(0), Stars(1), Stars(2), Stars(3)],
            Sky::Fog => &[Base, Mist(false), Mist(true)],
            Sky::Storm if self.animate => &[Base, Drift, Flash(false), Flash(true), Fall],
            Sky::Storm | Sky::Snow | Sky::Rain => &[Base, Drift, Fall],
            _ => &[Base, Drift],
        };
        for &effect in effects {
            let layer = gfx.layer()?;
            match effect {
                Base => layer.paint(w, 40.0, k, |p| self.base(p))?,
                Drift => layer.paint(2.0 * w, 40.0, k, |p| self.drift(p, w))?,
                Fall => layer.paint(w, 80.0, k, |p| self.fall(p))?,
                Stars(group) => layer.paint(w, 40.0, k, |p| stars(p, group, self.dark))?,
                Flash(left) => layer.paint(w, 40.0, k, |p| lightning(p, left))?,
                Mist(low) => layer.paint(2.0 * w, 40.0, k, |p| {
                    let tile = fog((2.0 * r.w).round() as u32, (2.0 * r.h).round() as u32, self.dark, low);
                    for x in [0.0, w] {
                        p.image(&tile, rect(x, 0.0, w, 40.0), 0.0, 1.0);
                    }
                })?,
            }
            layer.brush().SetScale(Vector2 { X: 0.5, Y: 0.5 })?;
            let brush = c.CreateMaskBrush()?;
            brush.SetSource(layer.brush())?;
            brush.SetMask(mask.brush())?;
            let sprite = c.CreateSpriteVisual()?;
            sprite.SetSize(size)?;
            sprite.SetBrush(&brush)?;
            visual.Children()?.InsertAtTop(&sprite)?;
            if self.animate && !matches!(effect, Base) {
                let a = c.CreateScalarKeyFrameAnimation()?;
                let linear = c.CreateLinearEasingFunction()?;
                let seconds = match effect {
                    Stars(group) => {
                        for i in 0..=8 {
                            let t = i as f32 / 8.0;
                            let value = 0.56 + 0.39 * (std::f32::consts::TAU * t + group as f32 * 1.57).sin();
                            a.InsertKeyFrame(t, value)?;
                        }
                        2.4 + group as f32 * 0.83
                    }
                    Flash(left) => {
                        sprite.SetOpacity(0.0)?;
                        let start = if left { 7.2 } else { 1.0 };
                        a.InsertKeyFrame(0.0, 0.0)?;
                        for (dt, opacity) in [(0.0, 0.0), (0.04, 1.0), (0.16, 0.15), (0.19, 0.95), (0.29, 0.38), (0.58, 0.0)] {
                            a.InsertKeyFrameWithEasingFunction((start + dt) / 12.4, opacity, &linear)?;
                        }
                        a.InsertKeyFrame(1.0, 0.0)?;
                        12.4
                    }
                    _ => {
                        let (from, to, duration) = match effect {
                            Fall => (-r.h, 0.0, if self.sky == Sky::Snow { 3.8 } else { 0.72 }),
                            Mist(true) => (-r.w, 0.0, 53.0),
                            Mist(false) => (0.0, -r.w, 36.0),
                            _ => (0.0, -r.w, if self.sky == Sky::Clear { 42.0 } else { 23.0 }),
                        };
                        a.InsertKeyFrame(0.0, from)?;
                        a.InsertKeyFrameWithEasingFunction(1.0, to, &linear)?;
                        duration
                    }
                };
                a.SetDuration(span(Duration::from_secs_f32(seconds)))?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                match effect {
                    Stars(_) | Flash(_) => sprite.StartAnimation(h!("Opacity"), &a)?,
                    Fall => layer.brush().StartAnimation(h!("Offset.Y"), &a)?,
                    _ => layer.brush().StartAnimation(h!("Offset.X"), &a)?,
                }
            }
            layers.push(layer);
        }
        Ok(Backdrop { visual, mask, banded: false, _layers: layers })
    }
}

#[derive(Clone, Copy)]
enum Effect {
    Base,
    Drift,
    Fall,
    Mist(bool),
    Stars(usize),
    Flash(bool),
}

fn halo(p: &Painter, x: f32, y: f32, radius: f32, color: Color, strength: f32) {
    for n in 1..=16 {
        p.circle(x, y, radius * n as f32 / 16.0, color.alpha(strength / 16.0));
    }
}

fn stars(p: &Painter, group: usize, dark: bool) {
    let light = if dark { Color::WHITE } else { rgb(0x314772) };
    for i in (group..40).step_by(4) {
        let x = p.area().w * ((i * 37 + 3) % 101) as f32 / 101.0;
        let y = ((i * i * 11 + i * 23 + 3) % 103) as f32 * 0.39;
        if (x - 12.0).hypot(y - 7.0) < 11.0 {
            continue;
        }
        if i % 7 == 0 {
            p.fill(rect(x - 1.3, y - 0.15, 2.6, 0.3), 0.15, light.alpha(0.7));
            p.fill(rect(x - 0.15, y - 1.5, 0.3, 3.0), 0.15, light.alpha(0.7));
        }
        p.circle(x, y, 0.25 + (i % 5) as f32 * 0.085, light);
    }
}

fn lightning(p: &Painter, left: bool) {
    let w = p.area().w;
    let x = if left { w * 0.2 } else { w * 0.8 };
    let mut seed: u32 = if left { 163 } else { 17 };
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f32 / u32::MAX as f32 - 0.5
    };
    halo(p, x, 9.0, 56.0, rgb(0x969fff), 0.85);
    halo(p, x, 9.0, 26.0, rgb(0xe4ebff), 1.1);
    let stroke = |path: &[(f32, f32)], width: f32, color| {
        let mut shape = path.to_vec();
        shape.extend(path.iter().rev().map(|(x, y)| (x + width, *y)));
        p.contours(&[shape], p.area(), color);
    };
    let mut path = vec![(x, -1.0)];
    for j in 1..=22 {
        let (px, _) = path[j - 1];
        let point = (px + random() * 5.2, j as f32 * 2.0 + random() * 1.8);
        path.push(point);
        if j % 3 == 1 {
            let mut branch = vec![point];
            let dx = if j % 2 == 0 { 1.6 } else { -1.6 };
            for _ in 0..7 {
                let &(bx, by) = branch.last().unwrap();
                branch.push((bx + dx + random() * 2.5, by + 1.1 + random() * 1.9));
            }
            stroke(&branch, 0.42, rgb(0xd0d8ff).alpha(0.82));
        }
    }
    for (width, alpha) in [(3.2, 0.16), (1.6, 0.35), (0.85, 0.7)] {
        let glow: Vec<_> = path.iter().map(|(x, y)| (x - width * 0.5 + 0.25, *y)).collect();
        stroke(&glow, width, rgb(0xb7bdff).alpha(alpha));
    }
    stroke(&path, 0.54, Color::WHITE);
}

// Periodic value noise makes the two veils loop without a visible join.
fn noise(u: f32, v: f32, period: u32) -> f32 {
    let at = |x: u32, y: u32| {
        let n = (x % period).wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b);
        let n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
        (n ^ (n >> 15)) as f32 / u32::MAX as f32 - 0.5
    };
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let (x, y) = (u as u32, v as u32);
    let a = smooth(u.fract());
    let b = smooth(v.fract());
    let row = |j| at(x, j) * (1.0 - a) + at(x + 1, j) * a;
    row(y) * (1.0 - b) + row(y + 1) * b
}

fn fog(w: u32, h: u32, dark: bool, low: bool) -> Rc<smooth_compose::Bitmap> {
    let ink = if dark { [240, 234, 222] } else { [104, 79, 56] };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let mut z = 0.0;
            for f in [1, 2, 4, 8, 16, 32] {
                z += noise(u * (3 * f) as f32, (if low { 11.0 } else { 30.0 }) + v * 2.35 * f as f32, 3 * f) / f as f32;
            }
            let t = ((v - 0.41 + 0.52 * z) * 1.95).clamp(0.0, 1.0);
            let alpha = if low { 0.47 * t * t * (3.0 - 2.0 * t) * (0.45 + 0.27 * z) } else { 0.73 * (0.36 + z * 0.66).clamp(0.0, 1.0) * (0.55 + 0.45 * v) };
            pixels.extend(ink.map(|c| (c as f32 * alpha).round() as u8));
            pixels.push((255.0 * alpha).round() as u8);
        }
    }
    smooth_compose::Bitmap::new(w, h, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fog_is_low_and_seamless() {
        let mist = fog(328, 100, true, true);
        for row in mist.bgra.chunks_exact(mist.w as usize * 4) {
            assert!(row[3].abs_diff(row[row.len() - 1]) < 10);
        }
        assert!(mist.bgra[..328 * 4].iter().all(|&b| b < 5));
        assert!(mist.bgra[99 * 328 * 4..].iter().any(|&b| b > 45));
    }

    #[test]
    fn band_softens_both_edges_without_dimming_the_middle() {
        let mask = band_mask(164, 50);
        let alpha = |y: usize| mask.bgra[(y * 164 + 82) * 4 + 3];
        assert_eq!((alpha(0), alpha(25), alpha(49)), (204, 255, 204));
        for y in 0..5 {
            assert!(alpha(y) < alpha(y + 1));
            assert_eq!(alpha(y), alpha(49 - y));
        }
    }

    #[test]
    fn weather_backdrops_cover_day_and_night() {
        let easel = crate::ui::tests::Easel::new();
        for sky in [Sky::Clear, Sky::Partly, Sky::Cloudy, Sky::Fog, Sky::Rain, Sky::Snow, Sky::Storm] {
            for day in [true, false] {
                let scene = Scene { sky, day, dark: true, animate: true };
                let r = rect(0.0, 0.0, 164.0, 50.0);
                let mut bg = scene.build(&easel.gfx, r).unwrap();
                bg.set_banded(r, true).unwrap();
                assert_eq!(bg.visual.Scale().unwrap().X, 1.2);
                bg.set_banded(r, false).unwrap();
                assert_eq!(bg.visual.Scale().unwrap().X, 1.0);
                let still = Scene { dark: false, animate: false, ..scene }.build(&easel.gfx, rect(0.0, 0.0, 126.0, 40.0)).unwrap();
                if sky == Sky::Storm {
                    // Neither flash should be left on screen when motion is disabled.
                    assert_eq!(bg.visual.Children().unwrap().Count().unwrap(), 5);
                    assert_eq!(still.visual.Children().unwrap().Count().unwrap(), 3);
                }
            }
        }
    }
}
