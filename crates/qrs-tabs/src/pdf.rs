//! What a page of a file looks like: a PDF's own pictures (Ultimate Guitar prints each line of a tab as one), or the
//! page drawn when they hold no tab, and the words on the first page.

use std::path::Path;

use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;

use crate::img::Gray;
use crate::read::has_staff;

/// Pictures smaller than this can't hold a line of a tab.
const LEAST: (u32, u32) = (60, 40);
/// The most pages read, and the most pixels a picture may have.
const PAGES: usize = 60;
const PIXELS: u64 = 120_000_000;

#[derive(Default)]
struct Found {
    pictures: Vec<Gray>,
    /// Each letter with where it stands, in points: x, y, and its size.
    letters: Vec<(f64, f64, f64, String)>,
    look: bool,
}

impl Device<'_> for Found {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        if !self.look {
            return;
        }
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let at = props.transform * g.transform();
            let p = at * Point::ZERO;
            // (glyphs are drawn a thousand units to the size)
            let size = ((at * Point::new(0.0, 1000.0)) - p).hypot();
            self.letters.push((p.x, p.y, size, text));
        }
    }

    fn draw_image(&mut self, image: Image<'_, '_>, _: ImageDrawProps<'_>) {
        let (w, h) = (image.width(), image.height());
        if w < LEAST.0 || h < LEAST.1 || w as u64 * h as u64 > PIXELS {
            return;
        }
        if let Image::Raster(r) = image {
            r.with_rgba(
                |d, _| {
                    self.pictures.push(match d {
                        ImageData::Rgb(d) => Gray::from_rgb(d.width as usize, d.height as usize, &d.data),
                        ImageData::Luma(d) => Gray {
                            w: d.width as usize,
                            h: d.height as usize,
                            px: d.data,
                        },
                    })
                },
                None,
            );
        }
    }
}

/// Letters into lines, top to bottom; a wide gap becomes two spaces.
fn lines(mut l: Vec<(f64, f64, f64, String)>) -> Vec<String> {
    l.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut rows: Vec<(f64, Vec<(f64, f64, String)>)> = Vec::new();
    for (x, y, size, s) in l {
        match rows.last_mut() {
            Some(r) if (r.0 - y).abs() < 0.3 * size.max(1.0) => r.1.push((x, size, s)),
            _ => rows.push((y, vec![(x, size, s)])),
        }
    }
    rows.into_iter()
        .map(|(_, mut r)| {
            r.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut out = String::new();
            let mut last: Option<f64> = None;
            for (x, size, s) in r {
                if let Some(gap) = last.map(|l| (x - l) / size.max(1.0))
                    && gap > 1.6
                {
                    out.push_str("  ");
                }
                last = Some(x);
                out.push_str(&s);
            }
            out.trim().to_string()
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// A file's pages as pictures, and the lines of text on its first page.
pub fn open(file: &Path) -> Result<(Vec<Gray>, Vec<String>), String> {
    let data = std::fs::read(file).map_err(|e| format!("The file can't be read: {e}"))?;
    if !data[..data.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
        let p = image::load_from_memory(&data)
            .map_err(|_| "This isn't a PDF or a picture quickRS can open".to_string())?
            .to_rgba8();
        // (a see-through picture is on white paper)
        let on_white =
            |p: &image::Rgba<u8>| [0, 1, 2].map(|i| 255 - ((255 - p[i] as u32) * p[3] as u32 / 255) as u8);
        let rgb: Vec<u8> = p.pixels().flat_map(on_white).collect();
        let g = Gray::from_rgb(p.width() as usize, p.height() as usize, &rgb);
        return Ok((vec![g], Vec::new()));
    }
    let pdf = Pdf::new(data).map_err(|_| "This PDF is damaged or locked with a password".to_string())?;
    let mut found = Found {
        look: true,
        ..Default::default()
    };
    let mut words = Vec::new();
    for (i, page) in pdf.pages().iter().take(PAGES).enumerate() {
        let cache = InterpreterCache::new();
        let all = Rect::new(-1e5, -1e5, 1e5, 1e5);
        let mut c = Context::new(
            Affine::IDENTITY,
            all,
            &cache,
            pdf.xref(),
            InterpreterSettings::default(),
        );
        interpret_page(page, &mut c, &mut found);
        if i == 0 {
            words = lines(std::mem::take(&mut found.letters));
            found.look = false;
        }
    }
    if found.pictures.iter().any(has_staff) {
        return Ok((found.pictures, words));
    }
    Ok((draw(&pdf), words))
}

/// The pages drawn at 200 dots an inch.
fn draw(pdf: &Pdf) -> Vec<Gray> {
    let cache = hayro::RenderCache::new();
    let scale = 200.0 / 72.0;
    pdf.pages()
        .iter()
        .take(PAGES)
        .filter(|p| {
            let (w, h) = p.render_dimensions();
            (1.0..4000.0).contains(&w) && (1.0..4000.0).contains(&h)
        })
        .map(|page| {
            let p = hayro::render(
                page,
                &cache,
                &InterpreterSettings::default(),
                &hayro::RenderSettings::default(),
                &hayro::PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            let (w, h) = (p.width() as usize, p.height() as usize);
            let rgb: Vec<u8> = p
                .data_as_u8_slice()
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            Gray::from_rgb(w, h, &rgb)
        })
        .collect()
}
