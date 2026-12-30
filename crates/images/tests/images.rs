//! Image decoding and conversion of `wing-images`.

use std::{ffi::OsStr, fs, path::PathBuf};

use image::{DynamicImage, ImageFormat, RgbImage};
use wing_images::{
	all_compatible_extensions, convert_image, format_image, scale_dimensions, ConvertibleExtension,
	Error,
};

/// A folder under the system temp folder, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
	fn new(name: &str) -> Self {
		let path = std::env::temp_dir().join(format!("wing-images-{}-{name}", std::process::id()));
		fs::create_dir_all(&path).expect("create temp dir");
		Self(path)
	}

	fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
		let path = self.0.join(name);
		fs::write(&path, bytes).expect("write temp file");
		path
	}
}

impl Drop for TempDir {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

const WIDE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#;
const TALL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="400"><rect width="100" height="400" fill="blue"/></svg>"#;

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
	let mut out = std::io::Cursor::new(Vec::new());
	DynamicImage::ImageRgb8(RgbImage::new(width, height))
		.write_to(&mut out, ImageFormat::Png)
		.expect("encode png");
	out.into_inner()
}

#[test]
fn svg_images_render_at_the_target_pixel_count() {
	let dir = TempDir::new("svg");

	let wide = format_image(dir.file("wide.svg", WIDE_SVG)).expect("SVG should render");
	// 262144 pixels at 2:1 is about 724 x 362.
	assert_eq!((wide.width(), wide.height()), (724, 362));
	let pixel = wide.to_rgba8().get_pixel(10, 10).0;
	assert_eq!(pixel, [255, 0, 0, 255]);

	let tall = format_image(dir.file("tall.SVG", TALL_SVG)).expect("SVG should render");
	assert_eq!((tall.width(), tall.height()), (256, 1024));
}

#[test]
fn broken_svg_files_report_an_svg_error() {
	let dir = TempDir::new("bad-svg");
	let err = format_image(dir.file("bad.svg", b"<svg")).unwrap_err();
	assert!(matches!(err, Error::USvg(_)), "{err}");
}

#[test]
fn generic_images_decode_with_the_image_crate() {
	let dir = TempDir::new("png");
	let image = format_image(dir.file("small.png", &png_bytes(3, 2))).expect("PNG should decode");
	assert_eq!((image.width(), image.height()), (3, 2));

	let err = format_image(dir.file("broken.png", b"not a png")).unwrap_err();
	assert!(matches!(err, Error::Image(_)), "{err}");
}

/// Thumbnails are offered for every extension of this list, so each has to be more than a name.
#[test]
fn every_listed_image_is_read() {
	let dir = TempDir::new("listed");
	for ext in all_compatible_extensions() {
		let format = match ext.as_str() {
			"bmp" | "dib" => ImageFormat::Bmp,
			"ff" => ImageFormat::Farbfeld,
			"gif" => ImageFormat::Gif,
			"ico" => ImageFormat::Ico,
			"jpg" | "jpeg" => ImageFormat::Jpeg,
			"png" => ImageFormat::Png,
			"pnm" => ImageFormat::Pnm,
			"qoi" => ImageFormat::Qoi,
			"tga" | "icb" | "vda" | "vst" => ImageFormat::Tga,
			"tiff" | "tif" => ImageFormat::Tiff,
			"webp" => ImageFormat::WebP,
			"svg" | "svgz" => {
				let path = dir.file(&format!("image.{ext}"), WIDE_SVG);
				assert!(format_image(path).is_ok(), "{ext}");
				continue;
			}
			// PDFium and libheif read these, and nothing here writes them.
			"pdf" | "hif" | "heif" | "heifs" | "heic" | "heics" | "avif" | "avci" | "avcs" => {
				continue
			}
			_ => panic!("no sample for {ext}"),
		};
		let image = match format {
			ImageFormat::Farbfeld => DynamicImage::new_rgba16(40, 20),
			ImageFormat::Ico => DynamicImage::new_rgba8(40, 20),
			_ => DynamicImage::new_rgb8(40, 20),
		};
		let mut bytes = std::io::Cursor::new(Vec::new());
		image
			.write_to(&mut bytes, format)
			.unwrap_or_else(|e| panic!("cannot make a sample for {ext}: {e}"));
		for name in [&ext, &ext.to_uppercase()] {
			let path = dir.file(&format!("image.{name}"), bytes.get_ref());
			let read = format_image(path).unwrap_or_else(|e| panic!("{name}: {e}"));
			assert_eq!((read.width(), read.height()), (40, 20), "{name}");
		}
	}
}

#[test]
fn unsupported_or_missing_files_fail() {
	let dir = TempDir::new("unsupported");
	let err = format_image(dir.file("notes.txt", b"text")).unwrap_err();
	assert!(matches!(err, Error::Unsupported), "{err}");
	let err = format_image(dir.file("no-extension", b"text")).unwrap_err();
	assert!(matches!(err, Error::Unsupported), "{err}");

	let missing = dir.0.join("missing.png");
	let err = format_image(&missing).unwrap_err();
	assert!(
		matches!(err, Error::Io(_, ref path) if **path == *missing),
		"{err}"
	);
	assert!(err.to_string().contains("missing.png"), "{err}");
}

#[test]
fn files_over_the_size_limit_are_not_read() {
	let dir = TempDir::new("large");
	let path = dir.0.join("huge.png");
	// A sparse file: its length is over the limit without using the space.
	let file = fs::File::create(&path).unwrap();
	file.set_len(1024 * 1024 * 1024 + 1).unwrap();
	drop(file);

	let err = format_image(&path).unwrap_err();
	assert!(matches!(err, Error::TooLarge), "{err}");
}

#[test]
fn pdf_files_render_or_report_that_pdfium_is_missing() {
	let dir = TempDir::new("pdf");
	let path = dir.file("doc.pdf", b"%PDF-1.4\n%%EOF\n");
	match format_image(path) {
		// Without pdfium on this machine the handler says so.
		Err(Error::PdfiumUnavailable(_)) => {}
		// With pdfium, an empty document has no page to render.
		Err(Error::Pdfium(_)) => {}
		other => panic!("unexpected result for an empty PDF: {other:?}"),
	}
}

#[test]
fn converting_an_svg_reads_it_as_svg() {
	let dir = TempDir::new("convert");
	let svg = dir.file("logo.svg", WIDE_SVG);

	let image = convert_image(&svg, OsStr::new("png")).expect("SVG should convert to PNG");
	assert_eq!((image.width(), image.height()), (724, 362));

	let png = dir.file("photo.png", &png_bytes(4, 4));
	let image = convert_image(&png, OsStr::new("webp")).expect("PNG should convert to WebP");
	assert_eq!((image.width(), image.height()), (4, 4));

	let err = convert_image(&png, OsStr::new("txt")).unwrap_err();
	assert!(matches!(err, Error::Unsupported), "{err}");
}

#[test]
fn extensions_parse_case_insensitively() {
	let all = all_compatible_extensions();
	assert!(all.iter().any(|e| e == "png"));
	assert!(all.iter().any(|e| e == "svgz"));
	assert!(all.iter().any(|e| e == "pdf"));

	let names = [
		"bmp", "dib", "ff", "gif", "ico", "jpg", "jpeg", "png", "pnm", "qoi", "tga", "icb", "vda",
		"vst", "tiff", "tif", "hif", "heif", "heifs", "heic", "heics", "avif", "avci", "avcs",
		"svg", "svgz", "pdf", "webp",
	];
	for name in names {
		let ext = ConvertibleExtension::try_from(name.to_uppercase())
			.unwrap_or_else(|e| panic!("{name} should parse: {e}"));
		assert_eq!(ext.to_string().to_lowercase(), name);
		let heif_family = name.starts_with('h') || name.starts_with("av");
		assert_eq!(ext.should_rotate(), !heif_family, "{name}");
	}

	assert!(matches!(
		ConvertibleExtension::try_from(String::from("exe")),
		Err(Error::Unsupported)
	));
	assert!(matches!(
		ConvertibleExtension::try_from(std::path::Path::new("a/b.JPG")),
		Ok(ConvertibleExtension::Jpg)
	));
	assert!(matches!(
		ConvertibleExtension::try_from(std::path::Path::new("a/b")),
		Err(Error::Unsupported)
	));
}

#[test]
fn scale_dimensions_keeps_the_aspect_ratio() {
	assert_eq!(scale_dimensions(100.0, 100.0, 262_144.0), (512, 512));
	assert_eq!(scale_dimensions(2000.0, 1000.0, 262_144.0), (724, 362));
	assert_eq!(scale_dimensions(10.0, 40.0, 400.0), (10, 40));
}
