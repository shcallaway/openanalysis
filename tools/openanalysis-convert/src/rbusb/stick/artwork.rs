//! Cover art for a stick: the picture embedded in the audio file, as the two JPEGs Rekordbox
//! writes into `PIONEER/Artwork/<bucket>/` (80x80 for the track list, 240x240 for the deck).
//!
//! The picture is cut to a centred square, then scaled. PNG and JPEG pictures are read; any
//! other picture type (or a file with no picture) gives no artwork rather than an error.

use std::io::Cursor;
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, ImageFormat};
use lofty::file::TaggedFileExt;
use lofty::picture::PictureType;
use lofty::probe::Probe;
use sha2::{Digest, Sha256};

/// Edge of the small image (`a<id>.jpg`).
pub(super) const SMALL: u32 = 80;
/// Edge of the medium image (`a<id>_m.jpg`).
pub(super) const MEDIUM: u32 = 240;
/// JPEG quality of both images.
const QUALITY: u8 = 90;

/// The two sizes of one track's cover, and a hash of the picture they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cover {
    pub(super) small: Vec<u8>,
    pub(super) medium: Vec<u8>,
    /// SHA-256 of the embedded picture's bytes; equal pictures share one artwork row.
    pub(super) picture_sha256: [u8; 32],
}

fn square_jpeg(img: &DynamicImage, edge: u32) -> Option<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let rgb = cropped
        .resize_exact(edge, edge, FilterType::Lanczos3)
        .to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, QUALITY)
        .write_image(&rgb, edge, edge, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

/// The cover embedded in the audio file at `path`, front cover first.
pub(super) fn read_cover(path: &Path) -> Option<Cover> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let pictures: Vec<_> = tagged.tags().iter().flat_map(|t| t.pictures()).collect();
    let picture = pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())?;
    let bytes = picture.data();
    let format = image::guess_format(bytes).ok()?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png) {
        return None;
    }
    let img = image::load(Cursor::new(bytes), format).ok()?;
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    Some(Cover {
        small: square_jpeg(&img, SMALL)?,
        medium: square_jpeg(&img, MEDIUM)?,
        picture_sha256: Sha256::digest(bytes).into(),
    })
}
