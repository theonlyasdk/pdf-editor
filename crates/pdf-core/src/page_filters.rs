use crate::document::CoreError;
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageFilter {
    Threshold { level: u8, inverted: bool },
    Grayscale,
    Invert,
    Brightness { value: i16 },
    Contrast { value: i16 },
    Saturation { value: i16 },
    Gamma { value: f32 },
    Sepia { value: u8 },
    Temperature { value: i16 },
    Posterize { value: u8 },
    CleanBackground { value: u8 },
    Sharpen { value: u8 },
    Despeckle { value: u8 },
}

impl PageFilter {
    /// Both the preview and PDF writer consume these RGB colors from a rendered page.
    pub fn colors(
        self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<impl ExactSizeIterator<Item = [u8; 3]> + '_, CoreError> {
        let width = width as usize;
        let pixel_count = rgba.len() / 4;
        if width == 0
            || height == 0
            || rgba.len() % 4 != 0
            || width.checked_mul(height as usize) != Some(pixel_count)
        {
            return Err(CoreError::ValidationFailed("Invalid page bitmap.".into()));
        }
        let transform = Transform::from(self);
        Ok(rgba.chunks_exact(4).enumerate().map(move |(index, pixel)| {
            let color = [pixel[0], pixel[1], pixel[2]];
            transform.color(color, rgba, index, width, pixel_count)
        }))
    }
}

enum Transform {
    Threshold { level: u8, inverted: bool },
    Grayscale,
    Channels([u8; 256]),
    Saturation(f32),
    Sepia(f32),
    Temperature(f32),
    Sharpen(f32),
    Despeckle(f32),
}

impl From<PageFilter> for Transform {
    fn from(filter: PageFilter) -> Self {
        match filter {
            PageFilter::Threshold { level, inverted } => Self::Threshold { level, inverted },
            PageFilter::Grayscale => Self::Grayscale,
            PageFilter::Invert => Self::Channels(std::array::from_fn(|i| 255 - i as u8)),
            PageFilter::Brightness { value } => {
                let offset = 255.0 * signed_amount(value);
                Self::lookup(|channel| channel + offset)
            }
            PageFilter::Contrast { value } => {
                let factor = 1.0 + signed_amount(value);
                Self::lookup(|channel| 127.5 + (channel - 127.5) * factor)
            }
            PageFilter::Saturation { value } => Self::Saturation(1.0 + signed_amount(value)),
            PageFilter::Gamma { value } => {
                let exponent = 1.0 / value.clamp(0.2, 3.0);
                Self::lookup(|channel| 255.0 * (channel / 255.0).powf(exponent))
            }
            PageFilter::Sepia { value } => Self::Sepia(amount(value)),
            PageFilter::Temperature { value } => Self::Temperature(signed_amount(value)),
            PageFilter::Posterize { value } => {
                let steps = f32::from(value.clamp(2, 16) - 1);
                Self::lookup(|channel| (channel * steps / 255.0).round() * 255.0 / steps)
            }
            PageFilter::CleanBackground { value } => {
                let scale = 255.0 / f32::from(value.clamp(128, 255));
                Self::lookup(|channel| channel * scale)
            }
            PageFilter::Sharpen { value } => Self::Sharpen(amount(value)),
            PageFilter::Despeckle { value } => Self::Despeckle(amount(value)),
        }
    }
}

impl Transform {
    fn lookup(map: impl Fn(f32) -> f32) -> Self {
        Self::Channels(std::array::from_fn(|i| byte(map(i as f32))))
    }

    fn color(
        &self,
        rgb: [u8; 3],
        rgba: &[u8],
        index: usize,
        width: usize,
        pixel_count: usize,
    ) -> [u8; 3] {
        match *self {
            Self::Threshold { level, inverted } => {
                [if (luminance(rgb) > level) ^ inverted {
                    255
                } else {
                    0
                }; 3]
            }
            Self::Grayscale => [luminance(rgb); 3],
            Self::Channels(ref lookup) => rgb.map(|channel| lookup[channel as usize]),
            Self::Saturation(factor) => {
                let gray = f32::from(luminance(rgb));
                rgb.map(|channel| byte(gray + (f32::from(channel) - gray) * factor))
            }
            Self::Sepia(strength) => {
                let [red, green, blue] = rgb.map(f32::from);
                let target = [
                    0.393 * red + 0.769 * green + 0.189 * blue,
                    0.349 * red + 0.686 * green + 0.168 * blue,
                    0.272 * red + 0.534 * green + 0.131 * blue,
                ];
                blend(rgb, target.map(byte), strength)
            }
            Self::Temperature(warmth) => {
                // Shift midtones in opposite directions while keeping black and white neutral.
                let shift = |channel: u8, temperature: f32| {
                    let channel = f32::from(channel);
                    byte(channel + temperature * channel * (255.0 - channel) / 255.0)
                };
                [shift(rgb[0], warmth), rgb[1], shift(rgb[2], -warmth)]
            }
            Self::Sharpen(strength) if has_neighbors(index, width, pixel_count) => {
                let neighbors = [index - width, index - 1, index + 1, index + width];
                std::array::from_fn(|channel| {
                    let center = f32::from(rgb[channel]);
                    let average = neighbors
                        .iter()
                        .map(|&i| f32::from(rgba[i * 4 + channel]))
                        .sum::<f32>()
                        / 4.0;
                    byte(center + strength * (center - average))
                })
            }
            Self::Despeckle(strength) if has_neighbors(index, width, pixel_count) => {
                let neighbors = [
                    index - width - 1,
                    index - width,
                    index - width + 1,
                    index - 1,
                    index + 1,
                    index + width - 1,
                    index + width,
                    index + width + 1,
                ];
                let darkest = neighbors
                    .map(|i| [rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2]])
                    .into_iter()
                    .min_by_key(|&neighbor| luminance(neighbor))
                    .unwrap();
                // Require a light ring around the dot so connected strokes are preserved.
                if luminance(darkest).saturating_sub(luminance(rgb)) >= 24 {
                    blend(rgb, darkest, strength)
                } else {
                    rgb
                }
            }
            Self::Sharpen(_) | Self::Despeckle(_) => rgb,
        }
    }
}

fn has_neighbors(index: usize, width: usize, pixel_count: usize) -> bool {
    let column = index % width;
    column > 0 && column + 1 < width && index >= width && index < pixel_count - width
}

fn luminance([r, g, b]: [u8; 3]) -> u8 {
    ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000) as u8
}

fn byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

fn amount(value: u8) -> f32 {
    f32::from(value.min(100)) / 100.0
}

fn signed_amount(value: i16) -> f32 {
    f32::from(value.clamp(-100, 100)) / 100.0
}

fn blend(source: [u8; 3], target: [u8; 3], strength: f32) -> [u8; 3] {
    std::array::from_fn(|channel| {
        let source = f32::from(source[channel]);
        byte(source + (f32::from(target[channel]) - source) * strength)
    })
}
