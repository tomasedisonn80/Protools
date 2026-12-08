//! Desktop score print job. The preview and PDF use the same paginated engraving.

use super::{Part, PrintSpacing, ScorePaper, ScorePaperSize, ScoreSetup, layout, print_svg};
use craft_pdf::write_raster::print::{ImageData, PdfImage, PdfInfo, PdfPage, Placement};
use resvg::{tiny_skia, usvg};
use soundcraft_model::{Session, TrackId};
use std::{
    ops::Range,
    path::Path,
    sync::{Arc, OnceLock},
};

const MAX_PAGES: usize = 128;
const NATIVE_WIDTH: f64 = 794.0;
const PRINT_DPI: f64 = 200.0;

#[derive(Clone, Debug)]
pub struct PrintPlan {
    pub title: String,
    pub names: Vec<String>,
    /// Zero-based half-open ranges in printing order.
    pub pages: Vec<Range<usize>>,
    setup: ScoreSetup,
    paper: ScorePaper,
    parts: Vec<Part>,
}

pub struct Sheet {
    pub width: u32,
    pub height: u32,
    pub gray: Vec<u8>,
}

impl PrintPlan {
    pub fn for_session(session: &Session, tracks: &[TrackId]) -> Result<Self, String> {
        let mut paper = ScorePaper::from_session(session);
        if paper.size == ScorePaperSize::Automatic {
            paper.size = ScorePaperSize::A4;
        }
        Self::new(layout(session, tracks), ScoreSetup::from_session(session), paper)
    }

    fn new(parts: Vec<Part>, setup: ScoreSetup, mut paper: ScorePaper) -> Result<Self, String> {
        if parts.is_empty() {
            return Err("No MIDI or instrument parts to print.".into());
        }
        let bars = parts.iter().map(|part| part.measures.len()).max().unwrap_or(0).max(1);
        let per_system = setup.bars_per_system.clamp(1, 16) as usize;
        let systems = bars.div_ceil(per_system);
        let (width, height) = paper.printable_area_mm()?.ok_or("Select a physical page size.")?;
        let mut spacing = PrintSpacing::new(&parts, &setup, paper);
        let height_at = |spacing: &PrintSpacing, scale: f64| {
            let native = super::PRINT_TOP + super::PRINT_MARGIN + (parts.len() as f64 * super::PRINT_STAFF_ADVANCE + 40.0) * spacing.systems as f64;
            let (scalable, fixed) = spacing.heights(native);
            scalable * scale + fixed
        };
        let width_scale = width / NATIVE_WIDTH;
        let scale = if paper.staff_height_mm > 0.0 {
            paper.staff_height_mm / super::PRINT_STAFF_HEIGHT
        } else {
            spacing.systems = 1;
            let fixed = height_at(&spacing, 0.0);
            let scalable = height_at(&spacing, 1.0) - fixed;
            (6.0 / super::PRINT_STAFF_HEIGHT).min(width_scale).min((height - fixed) / scalable)
        };
        let mut fit = 0;
        if scale.is_finite() && scale > 0.0 && scale <= width_scale + 1e-9 {
            for n in 1..=systems {
                spacing.systems = n;
                if height_at(&spacing, scale) > height + 1e-7 {
                    break;
                }
                fit = n;
            }
        }
        if fit == 0 {
            return Err("One system does not fit the page. Reduce the staff height or margins, or choose larger paper.".into());
        }
        paper.staff_height_mm = scale * super::PRINT_STAFF_HEIGHT;
        let per_page = fit * per_system;
        let pages: Vec<_> = (0..bars).step_by(per_page).map(|first| first..(first + per_page).min(bars)).collect();
        if pages.len() > MAX_PAGES {
            return Err(format!("The score print limit is {MAX_PAGES} pages."));
        }
        let names = parts.iter().map(|part| part.name.clone()).collect();
        Ok(Self { title: setup.title.clone(), setup, paper, parts, names, pages })
    }

    pub fn sheet(&self, index: usize, dpi: f64) -> Result<Sheet, String> {
        let page = self.pages.get(index).ok_or("No such score page.")?;
        let parts = self
            .parts
            .iter()
            .map(|part| {
                let start = page.start.min(part.measures.len());
                let end = page.end.min(part.measures.len());
                Part { name: part.name.clone(), bass: part.bass, measures: part.measures[start..end].to_vec() }
            })
            .collect::<Vec<_>>();
        let mut setup = self.setup.clone();
        if self.pages.len() > 1 {
            setup.title = format!("{} — {}/{}", setup.title, index + 1, self.pages.len());
        }
        let svg = print_svg(&parts, &setup, self.paper)?;
        static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
        let fontdb = Arc::clone(FONTS.get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            for family in ["DejaVu Serif", "Times New Roman", "Liberation Serif", "Noto Serif"] {
                if fonts.query(&usvg::fontdb::Query { families: &[usvg::fontdb::Family::Name(family)], ..Default::default() }).is_some() {
                    fonts.set_serif_family(family);
                    break;
                }
            }
            Arc::new(fonts)
        }));
        let tree = usvg::Tree::from_str(&svg, &usvg::Options { fontdb, ..Default::default() }).map_err(|error| error.to_string())?;
        let pixels = (dpi.clamp(36.0, PRINT_DPI) / 96.0) as f32;
        let (width, height) = ((tree.size().width() * pixels).ceil() as u32, (tree.size().height() * pixels).ceil() as u32);
        let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Could not allocate a score page.")?;
        pixmap.fill(tiny_skia::Color::WHITE);
        resvg::render(&tree, tiny_skia::Transform::from_scale(pixels, pixels), &mut pixmap.as_mut());
        Ok(Sheet { width, height, gray: pixmap.data().chunks_exact(4).map(|pixel| pixel[0]).collect() })
    }

    pub fn pdf(&self) -> Result<Vec<u8>, String> {
        self.pdf_while(|| true)
    }

    pub fn pdf_while(&self, keep_printing: impl Fn() -> bool) -> Result<Vec<u8>, String> {
        let (w, h) = self.paper.dimensions_mm().ok_or("Select a physical page size.")?;
        let (width, height) = (w * 72.0 / 25.4, h * 72.0 / 25.4);
        let mut pages = Vec::with_capacity(self.pages.len());
        for i in 0..self.pages.len() {
            if !keep_printing() {
                return Err("Score print canceled.".into());
            }
            let Sheet { width: pixels_w, height: pixels_h, gray } = self.sheet(i, PRINT_DPI)?;
            let image =
                PdfImage { width: pixels_w, height: pixels_h, channels: 1, data: ImageData::Raw { bits: 8, samples: gray }, icc: None }.deflated()?;
            pages.push(PdfPage { width, height, images: vec![(image, Placement { x: 0.0, y: 0.0, width, height })] });
        }
        craft_pdf::write_raster::print::write(
            &pages,
            &PdfInfo { producer: "SoundCraft".into(), title: Some(self.title.clone()), ..Default::default() },
        )
    }

    pub fn deliver_pdf(path: &Path, bytes: &[u8]) -> crate::Result<()> {
        crate::io::write_score_print_pdf(path, bytes)
    }
}
