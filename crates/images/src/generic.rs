pub use crate::error::Result;
use crate::{consts::TGA_EXTENSIONS, ImageHandler};
use image::{DynamicImage, ImageFormat};
use std::path::Path;

pub struct GenericHandler {}

impl ImageHandler for GenericHandler {
	fn handle_image(&self, path: &Path) -> Result<DynamicImage> {
		let data = self.get_data(path)?; // this also makes sure the file isn't above the maximum size

		// A TGA file has no signature, so only its name says what it is.
		let is_tga = path.extension().is_some_and(|ext| {
			TGA_EXTENSIONS
				.iter()
				.any(|tga| ext.eq_ignore_ascii_case(tga))
		});
		Ok(if is_tga {
			image::load_from_memory_with_format(&data, ImageFormat::Tga)?
		} else {
			image::load_from_memory(&data)?
		})
	}
}
