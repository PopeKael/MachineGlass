use eframe::egui::{self, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

pub const BRASSWORKS_SOURCE_SIZE: [f32; 2] = [2170.0, 725.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinRegion {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl SkinRegion {
    pub const fn from_pixels(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x: x / BRASSWORKS_SOURCE_SIZE[0],
            y: y / BRASSWORKS_SOURCE_SIZE[1],
            width: width / BRASSWORKS_SOURCE_SIZE[0],
            height: height / BRASSWORKS_SOURCE_SIZE[1],
        }
    }

    pub fn in_canvas(self, canvas: Rect) -> Rect {
        Rect::from_min_size(
            Pos2::new(
                canvas.left() + self.x * canvas.width(),
                canvas.top() + self.y * canvas.height(),
            ),
            Vec2::new(self.width * canvas.width(), self.height * canvas.height()),
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MetricOpenings {
    pub gauge: SkinRegion,
    pub readout: SkinRegion,
}

pub struct SkinDefinition {
    pub name: &'static str,
    pub overlay_path: &'static str,
    pub overlay_png: &'static [u8],
    pub background_path: Option<&'static str>,
    pub background_png: Option<&'static [u8]>,
    pub metrics: [MetricOpenings; 7],
    pub navigation: SkinRegion,
    pub read_only_badge: SkinRegion,
    pub status_strip: SkinRegion,
    pub settings_button: SkinRegion,
    pub pin_button: SkinRegion,
    pub minimize_button: SkinRegion,
    pub maximize_button: SkinRegion,
    pub close_button: SkinRegion,
    pub drag_region: SkinRegion,
}

pub struct LoadedSkin {
    pub definition: &'static SkinDefinition,
    pub overlay: TextureHandle,
    pub active_pin: TextureHandle,
    pub background: Option<TextureHandle>,
}

const MODULE_CENTERS: [f32; 7] = [204.0, 501.0, 798.0, 1096.0, 1393.0, 1690.0, 1987.0];

pub static BRASSWORKS: SkinDefinition = SkinDefinition {
    name: "Brassworks",
    overlay_path: "assets/skins/brassworks-overlay.png",
    overlay_png: include_bytes!("../assets/skins/brassworks-overlay.png"),
    background_path: None,
    background_png: None,
    metrics: [
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[0] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[0] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[1] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[1] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[2] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[2] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[3] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[3] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[4] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[4] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[5] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[5] - 126.0, 406.0, 252.0, 204.0),
        },
        MetricOpenings {
            gauge: SkinRegion::from_pixels(MODULE_CENTERS[6] - 108.0, 176.0, 216.0, 162.0),
            readout: SkinRegion::from_pixels(MODULE_CENTERS[6] - 126.0, 406.0, 252.0, 204.0),
        },
    ],
    navigation: SkinRegion::from_pixels(461.0, 77.0, 325.0, 47.0),
    read_only_badge: SkinRegion::from_pixels(1797.0, 76.0, 327.0, 50.0),
    status_strip: SkinRegion::from_pixels(63.0, 657.0, 1020.0, 43.0),
    settings_button: SkinRegion::from_pixels(17.0, 7.0, 48.0, 49.0),
    pin_button: SkinRegion::from_pixels(807.0, 70.0, 78.0, 64.0),
    minimize_button: SkinRegion::from_pixels(1855.0, 0.0, 87.0, 57.0),
    maximize_button: SkinRegion::from_pixels(1940.0, 0.0, 115.0, 57.0),
    close_button: SkinRegion::from_pixels(2053.0, 0.0, 115.0, 57.0),
    drag_region: SkinRegion::from_pixels(64.0, 0.0, 870.0, 59.0),
};

impl LoadedSkin {
    pub fn load_brassworks(ctx: &egui::Context) -> Result<Self, String> {
        let definition = &BRASSWORKS;
        let overlay = load_png_texture(ctx, definition.name, definition.overlay_png)?;
        let active_pin = load_active_pin(ctx, definition.overlay_png)?;
        let background = definition
            .background_png
            .map(|png| load_png_texture(ctx, "background", png))
            .transpose()?;
        Ok(Self {
            definition,
            overlay,
            active_pin,
            background,
        })
    }
}

// Recolour only the cyan illumination in the existing button artwork.
fn load_active_pin(ctx: &egui::Context, bytes: &[u8]) -> Result<TextureHandle, String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| format!("Cannot decode pin artwork: {error}"))?
        .to_rgba8();
    let mut pin = image::imageops::crop_imm(&image, 807, 70, 78, 64).to_image();
    for pixel in pin.pixels_mut() {
        let [r, g, b, _] = pixel.0;
        if g > r && b > r {
            let strength = (f32::from(g.min(b) - r) / 60.0).min(1.0);
            let light = f32::from(g.max(b));
            let blend = |original: u8, target: f32| {
                (f32::from(original) * (1.0 - strength) + target * strength).round() as u8
            };
            pixel.0[0] = blend(r, light);
            pixel.0[1] = blend(g, light * 0.76);
            pixel.0[2] = blend(b, light * 0.24);
        }
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([78, 64], pin.as_raw());
    Ok(ctx.load_texture("machineglass-active-pin", image, TextureOptions::LINEAR))
}

fn load_png_texture(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> Result<TextureHandle, String> {
    let rgba = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| format!("Cannot decode {name} skin PNG: {error}"))?
        .to_rgba8();
    if rgba.dimensions() != (2170, 725) {
        return Err(format!(
            "{name} skin must be 2170×725; found {}×{}",
            rgba.width(),
            rgba.height()
        ));
    }
    let size = [rgba.width() as usize, rgba.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(ctx.load_texture(
        format!("machineglass-skin-{name}"),
        image,
        TextureOptions::LINEAR,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brassworks_layout_covers_seven_ordered_modules_and_dynamic_bars() {
        assert_eq!(BRASSWORKS.metrics.len(), 7);
        assert!(
            BRASSWORKS
                .metrics
                .windows(2)
                .all(|pair| pair[0].gauge.x < pair[1].gauge.x)
        );
        for slot in BRASSWORKS.metrics {
            assert!(slot.gauge.y < slot.readout.y);
            assert!(slot.gauge.width > 0.0 && slot.readout.width > 0.0);
        }
        assert!(BRASSWORKS.navigation.y < BRASSWORKS.status_strip.y);
    }

    #[test]
    fn overlay_alpha_windows_are_transparent_and_brass_art_is_opaque() {
        let image =
            image::load_from_memory_with_format(BRASSWORKS.overlay_png, image::ImageFormat::Png)
                .unwrap()
                .to_rgba8();
        assert_eq!(image.dimensions(), (2170, 725));
        for slot in BRASSWORKS.metrics {
            let gauge = slot.gauge;
            let center = ((gauge.x + gauge.width / 2.0) * 2170.0) as u32;
            let y = ((gauge.y + gauge.height / 2.0) * 725.0) as u32;
            assert_eq!(image.get_pixel(center, y).0[3], 0);
            let readout = slot.readout;
            let center = ((readout.x + readout.width / 2.0) * 2170.0) as u32;
            let y = ((readout.y + readout.height / 2.0) * 725.0) as u32;
            assert_eq!(image.get_pixel(center, y).0[3], 0);
        }
        assert_eq!(image.get_pixel(204, 355).0[3], 255);
        assert_eq!(image.get_pixel(40, 40).0[3], 255);
        assert_eq!(image.get_pixel(600, 100).0[3], 0);
        assert_eq!(image.get_pixel(1870, 100).0[3], 0);
        assert_eq!(image.get_pixel(500, 675).0[3], 0);
    }

    #[test]
    fn normalized_layout_fits_the_compact_art_canvas() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(780.0, 260.0));
        for slot in BRASSWORKS.metrics {
            let gauge = slot.gauge.in_canvas(canvas);
            let readout = slot.readout.in_canvas(canvas);
            assert!(canvas.contains_rect(gauge));
            assert!(canvas.contains_rect(readout));
            assert!(gauge.bottom() < readout.top());
        }
    }
}
