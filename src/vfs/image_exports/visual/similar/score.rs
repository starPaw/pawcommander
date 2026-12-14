//! Compare coarse spatial color and opacity, with a second pass for crops.
//! Integral images make the cost of a candidate window independent of its area.
use crate::operations::{Cancellation, TransferError};
use image::RgbaImage;

const GRID: usize = 10;
const CELLS: usize = GRID * GRID;
const CHANNELS: usize = 4;
const CROP_THRESHOLD: f32 = 0.84;
pub(super) const FLOOR: u8 = 78;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Score {
    pub(crate) percent: u8,
    pub(crate) cropped: bool,
}

#[derive(Clone, Copy)]
struct Window {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

struct Signature {
    values: [[f32; CHANNELS]; CELLS],
    mean: [f32; CHANNELS],
    energy: f32,
}

pub(super) struct Table {
    size: Window,
    sums: Vec<[u32; CHANNELS]>,
    full: Signature,
    contrast: f32,
}

impl Table {
    pub(super) fn build(image: &RgbaImage, cancel: &Cancellation) -> Result<Self, TransferError> {
        let w = image.width() as usize;
        let h = image.height() as usize;
        if w.min(h) < 16 || w.max(h) > super::EDGE as usize {
            return Err(super::small());
        }
        let mut sums = vec![[0; CHANNELS]; (w + 1) * (h + 1)];
        let mut squares = 0u64;
        for y in 0..h {
            cancel.check()?;
            let mut row = [0; CHANNELS];
            for x in 0..w {
                let [r, g, b, a] = image.get_pixel(x as u32, y as u32).0;
                let visible =
                    |v: u8| (u32::from(v) * u32::from(a) + 128 * u32::from(255 - a) + 127) / 255;
                let value = [visible(r), visible(g), visible(b), u32::from(a)];
                let index = y * (w + 1) + x + 1;
                for c in 0..CHANNELS {
                    row[c] += value[c];
                    squares += u64::from(value[c]) * u64::from(value[c]);
                    sums[index + w + 1][c] = sums[index][c] + row[c];
                }
            }
        }
        let size = Window { x: 0, y: 0, w, h };
        let full = Signature::new(&sums, w + 1, size);
        // The grid can average fine stripes or a checkerboard to a solid
        // color. Preserve RMS contrast of the actual visible pixels too.
        let n = (w * h) as u64;
        let totals = sums[h * (w + 1) + w];
        let squared_sums = totals.into_iter().map(|v| u64::from(v).pow(2)).sum::<u64>();
        let contrast = (((squares * n - squared_sums) as f64 / (n * n * CHANNELS as u64) as f64)
            .sqrt()) as f32;
        Ok(Self {
            size,
            sums,
            full,
            contrast,
        })
    }

    fn best_crop(&self, other: &Self, cancel: &Cancellation) -> Result<f32, TransferError> {
        if self.full.flat() || other.full.flat() {
            return Ok(0.);
        }
        let Window { w, h, .. } = self.size;
        let ratio = other.size.w as f32 / other.size.h as f32;
        let max_width = (w as f32).min(h as f32 * ratio);
        let mut best = 0f32;
        let mut region = self.size;
        let mut last = (0, 0);
        // Keep at least a quarter of the area. Smaller common regions are
        // too easy to confuse with incidental shared background.
        for fraction in [100, 94, 88, 82, 76, 70, 64, 58, 52] {
            let width = (max_width * fraction as f32 / 100.).round() as usize;
            let height = (width as f32 / ratio).round().min(h as f32) as usize;
            if width.min(height) < 16
                || width * height * 4 < w * h
                || width * height * 100 > w * h * 96
                || last == (width, height)
            {
                continue;
            }
            last = (width, height);
            let steps = |range: usize, size: usize| range.div_ceil((size / 14).max(1)).clamp(1, 12);
            let rows = steps(h - height, height);
            let cols = steps(w - width, width);
            for row in 0..=rows {
                cancel.check()?;
                for col in 0..=cols {
                    let area = Window {
                        x: col * (w - width) / cols,
                        y: row * (h - height) / rows,
                        w: width,
                        h: height,
                    };
                    let candidate = Signature::new(&self.sums, w + 1, area);
                    let score = other.full.similarity(&candidate, true);
                    if score > best {
                        best = score;
                        region = area;
                    }
                }
            }
        }
        // Refine the strongest window to remove grid-position bias.
        if best > 0.56 {
            for step in [4isize, 2, 1] {
                let current = region;
                for dw in [-step, 0, step] {
                    cancel.check()?;
                    let width = current.w.saturating_add_signed(dw);
                    let height = (width as f32 / ratio).round() as usize;
                    if width.min(height) < 16
                        || width > w
                        || height > h
                        || width * height * 4 < w * h
                        || width * height * 100 > w * h * 96
                    {
                        continue;
                    }
                    for dx in [-step, 0, step] {
                        for dy in [-step, 0, step] {
                            let area = Window {
                                x: current.x.saturating_add_signed(dx).min(w - width),
                                y: current.y.saturating_add_signed(dy).min(h - height),
                                w: width,
                                h: height,
                            };
                            let candidate = Signature::new(&self.sums, w + 1, area);
                            let score = other.full.similarity(&candidate, true);
                            if score > best {
                                best = score;
                                region = area;
                            }
                        }
                    }
                }
            }
        }
        Ok(best)
    }

    pub(super) fn compare(
        &self,
        other: &Self,
        cancel: &Cancellation,
    ) -> Result<Option<Score>, TransferError> {
        cancel.check()?;
        // Reserve 100 for equal oriented previews. This is deliberately not
        // a byte-identity claim about either original file.
        if self.size.w == other.size.w && self.size.h == other.size.h && self.sums == other.sums {
            return Ok(Some(Score {
                percent: 100,
                cropped: false,
            }));
        }
        if self.full.flat() && other.full.flat() && (self.contrast - other.contrast).abs() > 12. {
            return Ok(None);
        }
        let whole = self.full.similarity(&other.full, false);
        let crop = if whole > 0.975 {
            0.
        } else {
            self.best_crop(other, cancel)?
                .max(other.best_crop(self, cancel)?)
        };
        cancel.check()?;
        let cropped = crop >= CROP_THRESHOLD && crop > whole + 0.03;
        let score = if cropped {
            (crop - 0.02).min(0.98)
        } else {
            whole
        };
        let percent = (score * 100.).round().clamp(0., 99.) as u8;
        Ok((percent >= FLOOR).then_some(Score { percent, cropped }))
    }
}

impl Signature {
    fn new(sums: &[[u32; CHANNELS]], stride: usize, region: Window) -> Self {
        let mut values = [[0.; CHANNELS]; CELLS];
        let mut mean = [0.; CHANNELS];
        let mut magnitude = 0.;
        for y in 0..GRID {
            let top = region.y + y * region.h / GRID;
            let bottom = region.y + (y + 1) * region.h / GRID;
            for x in 0..GRID {
                let left = region.x + x * region.w / GRID;
                let right = region.x + (x + 1) * region.w / GRID;
                let area = ((bottom - top) * (right - left)) as f32;
                for channel in 0..CHANNELS {
                    let corner = |r: usize, c: usize| sums[r * stride + c][channel];
                    let total = corner(bottom, right) + corner(top, left)
                        - corner(bottom, left)
                        - corner(top, right);
                    let value = total as f32 / area;
                    values[y * GRID + x][channel] = value;
                    mean[channel] += value;
                    magnitude += value * value;
                }
            }
        }
        for item in &mut mean {
            *item /= CELLS as f32;
        }
        let energy = (magnitude - mean.iter().map(|v| v * v).sum::<f32>() * CELLS as f32).max(0.);
        Self {
            values,
            mean,
            energy,
        }
    }

    fn flat(&self) -> bool {
        self.energy < 16. * (CELLS * CHANNELS) as f32
    }

    fn similarity(&self, other: &Self, crop: bool) -> f32 {
        if crop && (self.flat() || other.flat()) {
            return 0.;
        }
        let mut deviation = 0.;
        let mut product = 0.;
        for (left, right) in self.values.iter().zip(&other.values) {
            for c in 0..CHANNELS {
                deviation += (left[c] - right[c]).abs();
                product += (left[c] - self.mean[c]) * (right[c] - other.mean[c]);
            }
        }
        let error = deviation / (CELLS * CHANNELS) as f32;
        if self.flat() || other.flat() {
            return if self.flat() && other.flat() && error <= 4. {
                1. - error / 24.
            } else {
                0.
            };
        }
        let structure = (product / (self.energy * other.energy).sqrt()).clamp(0., 1.);
        let color = (1. - error / 80.).clamp(0., 1.);
        (0.65 * structure + 0.35 * color).clamp(0., 1.)
    }
}
