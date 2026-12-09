//! Reader controls on the document engine: word boxes, links, auto-crop, zoom/fit/columns
//! views, PDF text reflow. (STUBS first; real code follows.)

use crate::{Document, Error, GreyImage, Reflow, Result};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: (i32, i32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Page(usize),
    Uri(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub rect: (i32, i32, u32, u32),
    pub target: LinkTarget,
    pub target_y: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Page,
    Width,
    Height,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Crop {
    None,
    Auto,
    Manual { left: f32, top: f32, right: f32, bottom: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub fit: Fit,
    pub zoom: f32,
    pub pan: (f32, f32),
    pub crop: Crop,
    pub columns: u8,
    pub column: u8,
    pub gamma: f32,
    pub contrast: f32,
    pub landscape: bool,
}

impl Default for View {
    fn default() -> Self {
        View { fit: Fit::Page, zoom: 1.0, pan: (0.0, 0.0), crop: Crop::None, columns: 1, column: 0, gamma: 1.0, contrast: 1.0, landscape: false }
    }
}

impl Document {
    pub fn words(&self, _page: usize, _w: u32, _h: u32) -> Result<Vec<Word>> {
        Ok(Vec::new())
    }
    pub fn word_at(&self, page: usize, w: u32, h: u32, x: i32, y: i32) -> Result<Option<Word>> {
        Ok(self.words(page, w, h)?.into_iter().find(|wd| {
            let (rx, ry, rw, rh) = wd.rect;
            x >= rx && y >= ry && x < rx + rw as i32 && y < ry + rh as i32
        }))
    }
    pub fn text_in(&self, _page: usize, _w: u32, _h: u32, _from: (i32, i32), _to: (i32, i32)) -> Result<(String, Vec<(i32, i32, u32, u32)>)> {
        Ok((String::new(), Vec::new()))
    }
    pub fn links(&self, _page: usize, _w: u32, _h: u32) -> Result<Vec<Link>> {
        Ok(Vec::new())
    }
    pub fn link_text(&self, _link: &Link, _max_chars: usize) -> Result<String> {
        Ok(String::new())
    }
    pub fn content_bbox(&self, _page: usize) -> Result<(f32, f32, f32, f32)> {
        Ok((0.0, 0.0, 1.0, 1.0))
    }
    pub fn render_view(&self, page: usize, w: u32, h: u32, _view: &View) -> Result<GreyImage> {
        self.render(page, w, h)
    }
    pub fn is_fixed_layout(&self) -> bool {
        !self.is_reflowable()
    }
    pub fn open_pdf_reflowed(path: &Path, reflow: &Reflow) -> Result<Document> {
        let _ = (path, reflow);
        Err(Error::Open("not implemented yet".into()))
    }
}
