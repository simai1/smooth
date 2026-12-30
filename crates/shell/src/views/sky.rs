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
            (Fog, _) => (0x465059, 0x768688),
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
        if self.sky == Storm {
            let x = a.w - 19.0;
            let bolt = vec![(x, 0.0), (x - 5.0, 9.0), (x - 2.0, 9.0), (x - 7.0, 18.0), (x + 1.0, 7.0), (x - 2.0, 7.0), (x + 3.0, 0.0)];
            p.contours(&[bolt], a, rgb(0xdacbff).alpha(0.73));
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
                    for i in 0..21 {
                        let y = ((i * 13 + 7) % 39) as f32;
                        let x = x + w * ((i * 37) % 97) as f32 / 97.0;
                        if self.day {
                            if i % 4 == 0 {
                                let sun = rgb(0xffda98);
                                p.fill_gradient(rect(x, 0.0, 15.0, 40.0), 0.0, &[(0.0, sun.alpha(0.0)), (0.5, sun.alpha(0.09)), (1.0, sun.alpha(0.0))], true);
                            }
                        } else {
                            p.circle(x, y, if i % 4 == 0 { 0.9 } else { 0.5 }, light.alpha(0.65));
                        }
                    }
                }
                Fog => {
                    for i in 0..8 {
                        let a = x + w * ((i * 13) % 17) as f32 / 17.0;
                        for n in 1..=5 {
                            let h = n as f32 * 0.8;
                            let clear = light.alpha(0.0);
                            p.fill_gradient(rect(a, 3.0 + i as f32 * 5.0 - h, w * 0.85, h * 2.0), h, &[(0.0, clear), (0.45, light.alpha(0.037)), (1.0, clear)], true);
                        }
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
        let k = r.h / 40.0;
        let w = r.w / k;
        let mask = gfx.layer()?;
        paint_mask(&mask, r, false)?;
        let mut layers = vec![];
        let wet = matches!(self.sky, Sky::Rain | Sky::Storm | Sky::Snow);
        for i in 0..if wet { 3 } else { 2 } {
            let layer = gfx.layer()?;
            match i {
                0 => layer.paint(w, 40.0, k, |p| self.base(p))?,
                1 => layer.paint(2.0 * w, 40.0, k, |p| self.drift(p, w))?,
                _ => layer.paint(w, 80.0, k, |p| self.fall(p))?,
            }
            let brush = c.CreateMaskBrush()?;
            brush.SetSource(layer.brush())?;
            brush.SetMask(mask.brush())?;
            let sprite = c.CreateSpriteVisual()?;
            sprite.SetSize(size)?;
            sprite.SetBrush(&brush)?;
            visual.Children()?.InsertAtTop(&sprite)?;
            if self.animate && i != 0 {
                let (axis, from, to, seconds) =
                    if i == 1 { (h!("Offset.X"), 0.0, -r.w, if self.sky == Sky::Clear { 42.0 } else { 23.0 }) } else { (h!("Offset.Y"), -r.h, 0.0, if self.sky == Sky::Snow { 3.8 } else { 0.72 }) };
                let a = c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrame(0.0, from)?;
                a.InsertKeyFrameWithEasingFunction(1.0, to, &c.CreateLinearEasingFunction()?)?;
                a.SetDuration(span(Duration::from_secs_f32(seconds)))?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                layer.brush().StartAnimation(axis, &a)?;
            }
            layers.push(layer);
        }
        Ok(Backdrop { visual, mask, banded: false, _layers: layers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                let _still = Scene { dark: false, animate: false, ..scene }.build(&easel.gfx, rect(0.0, 0.0, 126.0, 40.0)).unwrap();
            }
        }
    }
}
