//! EXIF parsing of `wing-media-metadata`, driven by TIFF blobs built with the
//! `exif` crate's writer.

use std::{io::Cursor, path::PathBuf};

use exif::{experimental::Writer, Field, In, Rational, SRational, Tag, Value};
use image::{DynamicImage, RgbaImage};
use wing_media_metadata::{
	exif::{
		ColorProfile, Composite, Flash, FlashMode, FlashValue, MediaDate, MediaLocation,
		Orientation, PlusCode, Resolution,
	},
	ExifMetadata,
};

fn field(tag: Tag, value: Value) -> Field {
	Field {
		tag,
		ifd_num: In::PRIMARY,
		value,
	}
}

fn ascii(tag: Tag, text: &str) -> Field {
	field(tag, Value::Ascii(vec![text.as_bytes().to_vec()]))
}

fn short(tag: Tag, values: &[u16]) -> Field {
	field(tag, Value::Short(values.to_vec()))
}

fn rational(tag: Tag, values: &[(u32, u32)]) -> Field {
	field(
		tag,
		Value::Rational(
			values
				.iter()
				.map(|&(num, denom)| Rational { num, denom })
				.collect(),
		),
	)
}

/// A TIFF file holding `fields`, which is enough for the EXIF reader.
fn tiff(fields: &[Field]) -> Vec<u8> {
	let mut writer = Writer::new();
	for field in fields {
		writer.push_field(field);
	}
	let mut out = Cursor::new(Vec::new());
	writer.write(&mut out, false).expect("TIFF should encode");
	out.into_inner()
}

fn metadata(fields: &[Field]) -> ExifMetadata {
	ExifMetadata::from_slice(&tiff(fields))
		.expect("EXIF should parse")
		.expect("EXIF should be present")
}

/// A file under the system temp folder, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
	fn new(name: &str, bytes: &[u8]) -> Self {
		let path =
			std::env::temp_dir().join(format!("wing-media-metadata-{}-{name}", std::process::id()));
		std::fs::write(&path, bytes).expect("write temp file");
		Self(path)
	}
}

impl Drop for TempFile {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.0);
	}
}

fn camera_fields() -> Vec<Field> {
	vec![
		ascii(Tag::Make, "Canon"),
		ascii(Tag::Model, "EOS R5"),
		short(Tag::ColorSpace, &[1]),
		short(Tag::CustomRendered, &[6]),
		rational(Tag::FocalLength, &[(50, 1)]),
		field(
			Tag::ShutterSpeedValue,
			Value::SRational(vec![SRational { num: 7, denom: 1 }]),
		),
		short(Tag::Flash, &[0x19]),
		short(Tag::Orientation, &[6]),
		ascii(Tag::LensMake, "Canon"),
		ascii(Tag::LensModel, "RF 50mm"),
		short(Tag::BitsPerSample, &[8, 8, 8]),
		rational(Tag::DigitalZoomRatio, &[(0, 1)]),
		short(Tag::PhotographicSensitivity, &[400]),
		ascii(Tag::Software, "Firmware 1.0"),
		ascii(Tag::BodySerialNumber, "0123"),
		ascii(Tag::LensSerialNumber, "4567"),
		short(Tag::Contrast, &[1]),
		short(Tag::Saturation, &[2]),
		short(Tag::Sharpness, &[0]),
		short(Tag::CompositeImage, &[2]),
		ascii(Tag::Artist, "Ana"),
		ascii(Tag::ImageDescription, "A \"quoted\" view"),
		ascii(Tag::Copyright, "CC0"),
		field(Tag::ExifVersion, Value::Undefined(b"0232".to_vec(), 0)),
		field(Tag::PixelXDimension, Value::Long(vec![4000])),
		field(Tag::PixelYDimension, Value::Long(vec![3000])),
	]
}

#[test]
fn reads_camera_and_image_fields() {
	let data = metadata(&camera_fields());

	assert_eq!(data.resolution, Resolution::new(4000, 3000));
	assert_eq!(data.artist.as_deref(), Some("Ana"));
	assert_eq!(data.description.as_deref(), Some("A quoted view"));
	assert_eq!(data.copyright.as_deref(), Some("CC0"));
	assert_eq!(data.exif_version.as_deref(), Some("2.32"));
	assert_eq!(data.date_taken, None);
	assert_eq!(data.location, None);

	let camera = &data.camera_data;
	assert_eq!(camera.device_make.as_deref(), Some("Canon"));
	assert_eq!(camera.device_model.as_deref(), Some("EOS R5"));
	assert_eq!(camera.color_space.as_deref(), Some("sRGB"));
	assert_eq!(camera.color_profile, Some(ColorProfile::Panorama));
	assert_eq!(camera.focal_length, Some(50.0));
	assert_eq!(camera.shutter_speed, Some(7.0));
	assert_eq!(camera.orientation, Orientation::CW90);
	assert_eq!(camera.lens_make.as_deref(), Some("Canon"));
	assert_eq!(camera.lens_model.as_deref(), Some("RF 50mm"));
	assert_eq!(camera.zoom, Some(1.0));
	assert_eq!(camera.iso, Some(400));
	assert_eq!(camera.software.as_deref(), Some("Firmware 1.0"));
	assert_eq!(camera.serial_number.as_deref(), Some("0123"));
	assert_eq!(camera.lens_serial_number.as_deref(), Some("4567"));
	assert_eq!(camera.composite, Some(Composite::General));
	assert_eq!(
		camera.flash,
		Some(Flash {
			mode: FlashMode::Auto,
			fired: Some(true),
			returned: None,
			red_eye_reduction: None,
		})
	);
}

#[test]
fn numeric_camera_fields_are_read_from_their_values() {
	let camera = metadata(&camera_fields()).camera_data;

	// These tags display as "8, 8, 8", "soft", "hard" and "normal".
	assert_eq!(camera.bit_depth, Some(8));
	assert_eq!(camera.contrast, Some(1));
	assert_eq!(camera.saturation, Some(2));
	assert_eq!(camera.sharpness, Some(0));
}

#[test]
fn bit_depth_falls_back_to_compressed_bits_per_pixel() {
	let data = metadata(&[rational(Tag::CompressedBitsPerPixel, &[(4, 1)])]);
	assert_eq!(data.camera_data.bit_depth, Some(4));
}

#[test]
fn resolution_falls_back_to_the_x_and_y_resolution() {
	let data = metadata(&[
		rational(Tag::XResolution, &[(72, 1)]),
		rational(Tag::YResolution, &[(300, 1)]),
	]);
	assert_eq!(data.resolution, Resolution::new(72, 300));
	assert_eq!(data.camera_data.orientation, Orientation::Normal);
	assert_eq!(data.camera_data.flash, None);
}

#[test]
fn flash_fields_decode_the_raw_exif_bits() {
	let flash = |code: u16| metadata(&[short(Tag::Flash, &[code])]).camera_data.flash;

	// 0x01: fired, no return detection, no mode bits.
	assert_eq!(
		flash(0x01),
		Some(Flash {
			mode: FlashMode::Unknown,
			fired: Some(true),
			returned: None,
			red_eye_reduction: None,
		})
	);
	// 0x10: flash off, did not fire.
	assert_eq!(
		flash(0x10),
		Some(Flash {
			mode: FlashMode::Off,
			fired: Some(false),
			returned: None,
			red_eye_reduction: None,
		})
	);
	// 0x47: forced on, fired, return detected, red eye reduction.
	assert_eq!(
		flash(0x47),
		Some(Flash {
			mode: FlashMode::Forced,
			fired: Some(true),
			returned: Some(true),
			red_eye_reduction: Some(true),
		})
	);
	// 0x0d: on, fired, return not detected.
	assert_eq!(
		flash(0x0d),
		Some(Flash {
			mode: FlashMode::On,
			fired: Some(true),
			returned: Some(false),
			red_eye_reduction: None,
		})
	);
}

#[test]
fn flash_values_convert_to_the_flash_they_describe() {
	for code in 0..=0x60_u32 {
		let value = FlashValue::new(code);
		assert!(!value.to_string().is_empty());
		let Some(raw) = value.code() else {
			assert_eq!(value, FlashValue::Unknown, "code {code:#x}");
			assert_eq!(Option::<Flash>::from(value), None);
			continue;
		};
		assert_eq!(raw, code, "{value:?} should keep its EXIF code");
		let flash = Option::<Flash>::from(value).expect("a known value has flash data");
		assert_eq!(flash.fired, Some(code & 0x01 != 0), "{value:?}");
		assert_eq!(
			flash.red_eye_reduction.is_some(),
			code & 0x40 != 0,
			"{value:?}"
		);
		assert_eq!(flash.mode, FlashMode::from(code), "{value:?}");
	}

	assert_eq!(FlashValue::Unknown.code(), None);
	assert_eq!(FlashValue::default(), FlashValue::Unknown);
	assert_eq!(
		Option::<Flash>::from(FlashValue::Fired),
		Some(Flash {
			mode: FlashMode::Unknown,
			fired: Some(true),
			returned: None,
			red_eye_reduction: None,
		})
	);
	assert_eq!(FlashMode::from(0x18), FlashMode::Auto);
	assert_eq!(FlashMode::from(0x09), FlashMode::On);
	assert_eq!(FlashMode::from(0x50), FlashMode::Off);
	assert_eq!(FlashMode::from(0x41), FlashMode::Forced);
	assert_eq!(FlashMode::from(0x02), FlashMode::Unknown);
}

#[test]
fn date_taken_prefers_the_original_date_with_its_offset() {
	let data = metadata(&[
		ascii(Tag::DateTime, "2025:01:01 00:00:00"),
		ascii(Tag::DateTimeOriginal, "2024:05:06 07:08:09"),
		ascii(Tag::OffsetTimeOriginal, "+02:00"),
	]);
	let date = data.date_taken.expect("a date should be read");
	assert!(matches!(date, MediaDate::Utc(_)), "{date:?}");
	assert_eq!(
		serde_json::to_value(&date).unwrap(),
		"2024-05-06 07:08:09 +0200"
	);
	assert_eq!(date.unix_timestamp(), 1_714_972_089);
}

#[test]
fn date_taken_falls_back_to_a_naive_date() {
	let data = metadata(&[ascii(Tag::DateTime, "2023:12:31 23:59:58")]);
	let date = data.date_taken.expect("a date should be read");
	assert!(matches!(date, MediaDate::Naive(_)), "{date:?}");
	assert_eq!(serde_json::to_value(&date).unwrap(), "2023-12-31 23:59:58");
	assert_eq!(date.unix_timestamp(), 1_704_067_198);

	let data = metadata(&[ascii(Tag::DateTime, "not a date")]);
	assert_eq!(data.date_taken, None);
}

#[test]
fn media_date_round_trips_through_serde() {
	let utc: MediaDate = serde_json::from_str("\"2024-05-06 07:08:09 -0300\"").unwrap();
	assert!(matches!(utc, MediaDate::Utc(_)));
	assert_eq!(
		serde_json::to_string(&utc).unwrap(),
		"\"2024-05-06 07:08:09 -0300\""
	);

	let naive: MediaDate = serde_json::from_str("\"2024-05-06 07:08:09\"").unwrap();
	assert!(matches!(naive, MediaDate::Naive(_)));
	assert_eq!(
		serde_json::to_string(&naive).unwrap(),
		"\"2024-05-06 07:08:09\""
	);

	let err = serde_json::from_str::<MediaDate>("\"yesterday\"").unwrap_err();
	assert!(err.to_string().contains("unable to parse"), "{err}");
	let err = serde_json::from_str::<MediaDate>("12").unwrap_err();
	assert!(err.to_string().contains("UTC_FORMAT_STR"), "{err}");
}

fn gps_fields(altitude_ref: u8) -> Vec<Field> {
	vec![
		ascii(Tag::GPSLatitudeRef, "S"),
		rational(Tag::GPSLatitude, &[(33, 1), (51, 1), (5400, 100)]),
		ascii(Tag::GPSLongitudeRef, "E"),
		rational(Tag::GPSLongitude, &[(151, 1), (12, 1), (3600, 100)]),
		field(Tag::GPSAltitudeRef, Value::Byte(vec![altitude_ref])),
		rational(Tag::GPSAltitude, &[(4255, 10)]),
		rational(Tag::GPSImgDirection, &[(2705, 10)]),
	]
}

fn location_json(location: &MediaLocation) -> serde_json::Value {
	serde_json::to_value(location).unwrap()
}

#[test]
fn location_reads_coordinates_altitude_and_direction() {
	let location = metadata(&gps_fields(0))
		.location
		.expect("a location should be read");

	assert_eq!(location.coordinates(), (-33.865, 151.21));
	assert_eq!(
		location.pluscode(),
		MediaLocation::new(-33.865, 151.21, None, None).pluscode()
	);
	let json = location_json(&location);
	// 425.5 m and 270.5 degrees are rationals; they round to whole numbers.
	assert_eq!(json["altitude"], 426);
	assert_eq!(json["direction"], 271);
}

#[test]
fn location_below_sea_level_has_a_negative_altitude() {
	let location = metadata(&gps_fields(1))
		.location
		.expect("a location should be read");
	assert_eq!(location_json(&location)["altitude"], -426);
}

#[test]
fn location_needs_both_coordinates() {
	let data = metadata(&[
		ascii(Tag::GPSLatitudeRef, "N"),
		rational(Tag::GPSLatitude, &[(10, 1), (0, 1), (0, 1)]),
	]);
	assert_eq!(data.location, None);

	let data = metadata(&[
		ascii(Tag::GPSLatitudeRef, "N"),
		rational(Tag::GPSLatitude, &[(10, 1), (0, 1)]),
		ascii(Tag::GPSLongitudeRef, "W"),
		rational(Tag::GPSLongitude, &[(10, 1), (0, 1), (0, 1)]),
	]);
	assert_eq!(data.location, None, "a two-part latitude is not DMS");
}

#[test]
fn media_location_clamps_and_updates_its_values() {
	let mut location = MediaLocation::new(95.123_456_789, -200.0, Some(200_000), Some(-5));
	assert_eq!(location.coordinates(), (90.0, -180.0));
	let json = location_json(&location);
	assert_eq!(json["altitude"], 125_000);
	assert_eq!(json["direction"], 0);

	location.update_latitude(47.000_062_5);
	location.update_longitude(8.000_062_5);
	assert_eq!(location.coordinates(), (47.000_062_5, 8.000_062_5));
	// Reference values from the Open Location Code test data.
	assert_eq!(location.pluscode().to_string(), "8FVC2222+22");
	for (lat, long, code) in [
		(20.370_062_5, 2.782_187_5, "7FG49QCJ+2V"),
		(-41.273_062_5, 174.785_937_5, "4VCPPQGP+Q9"),
	] {
		let place = MediaLocation::new(lat, long, None, None);
		assert_eq!(place.pluscode(), PlusCode::new(lat, long));
		assert_eq!(place.pluscode().to_string(), code);
	}

	location.update_altitude(-5000);
	location.update_direction(400);
	let json = location_json(&location);
	assert_eq!(json["altitude"], -1000);
	assert_eq!(json["direction"], 360);

	let rounded = MediaLocation::new(1.123_456_789_9, 2.0, None, None);
	assert_eq!(rounded.coordinates(), (1.123_456_79, 2.0));
	assert_eq!(location_json(&rounded)["altitude"], serde_json::Value::Null);
}

#[test]
fn media_location_parses_a_coordinate_pair() {
	let location = MediaLocation::try_from(String::from("32.47583923, -28.49238495")).unwrap();
	assert_eq!(location.coordinates(), (32.475_839_23, -28.492_384_95));

	let clamped = MediaLocation::try_from(String::from("100,-190")).unwrap();
	assert_eq!(clamped.coordinates(), (90.0, -180.0));

	for bad in ["", "1", "1,2,3", "north, east"] {
		assert!(
			MediaLocation::try_from(bad.to_string()).is_err(),
			"{bad:?} should not parse"
		);
	}
}

#[test]
fn plus_codes_are_validated() {
	for good in [
		"8FVC2222+22",
		"8FW4V74V+X8",
		"WR2C+2C Bibra Lake",
		"8FVC2222+",
	] {
		let code = PlusCode::try_from(good.to_string())
			.unwrap_or_else(|e| panic!("{good:?} should parse: {e}"));
		assert_eq!(code.to_string(), good);
	}
	for bad in [
		"",
		"8FVC2222",
		"+",
		"8FVC22222+22",
		"8FVC2222+222",
		"8FVA2222+22",
		"8fvc2222+22",
	] {
		assert!(
			PlusCode::try_from(bad.to_string()).is_err(),
			"{bad:?} should be rejected"
		);
	}
}

#[test]
fn plus_codes_with_more_than_one_separator_are_rejected() {
	for bad in ["++", "8FVC+222+22", "WR2C++2C"] {
		assert!(
			PlusCode::try_from(bad.to_string()).is_err(),
			"{bad:?} should be rejected"
		);
	}
}

#[test]
fn orientation_maps_exif_values_and_corrects_thumbnails() {
	let cases = [
		(1, Orientation::Normal, (3, 2)),
		(2, Orientation::MirroredHorizontal, (3, 2)),
		(3, Orientation::CW180, (3, 2)),
		(4, Orientation::MirroredVertical, (3, 2)),
		(5, Orientation::MirroredHorizontalAnd270CW, (2, 3)),
		(6, Orientation::CW90, (2, 3)),
		(7, Orientation::MirroredHorizontalAnd90CW, (2, 3)),
		(8, Orientation::CW270, (2, 3)),
		(0, Orientation::Normal, (3, 2)),
	];
	for (value, expected, dimensions) in cases {
		let orientation = Orientation::from(value);
		assert_eq!(orientation, expected, "value {value}");
		let image = DynamicImage::ImageRgba8(RgbaImage::new(3, 2));
		let corrected = orientation.correct_thumbnail(image);
		assert_eq!(
			(corrected.width(), corrected.height()),
			dimensions,
			"{expected:?}"
		);
	}

	let file = TempFile::new("orientation.tif", &tiff(&[short(Tag::Orientation, &[8])]));
	assert_eq!(Orientation::from_path(&file.0), Some(Orientation::CW270));
	assert_eq!(
		Orientation::from_path(file.0.with_extension("missing")),
		None
	);
}

#[test]
fn composite_and_color_profile_map_exif_values() {
	assert_eq!(Composite::from(1), Composite::False);
	assert_eq!(Composite::from(2), Composite::General);
	assert_eq!(Composite::from(3), Composite::Live);
	assert_eq!(Composite::from(9), Composite::Unknown);

	let file = TempFile::new("composite.tif", &tiff(&[short(Tag::CompositeImage, &[3])]));
	assert_eq!(Composite::source_composite(&file.0), Some(Composite::Live));
	assert_eq!(
		Composite::source_composite(file.0.with_extension("missing")),
		None
	);

	let profiles = [
		(0, ColorProfile::Custom, "Custom"),
		(1, ColorProfile::Normal, "Normal"),
		(
			2,
			ColorProfile::HDRNoOriginal,
			"HDR (with no original saved)",
		),
		(
			3,
			ColorProfile::HDRWithOriginal,
			"HDR (with original saved)",
		),
		(4, ColorProfile::OriginalForHDR, "Original for HDR image"),
		(6, ColorProfile::Panorama, "Panorama"),
		(7, ColorProfile::Portrait, "Portrait"),
		(8, ColorProfile::PortraitHDR, "HDR Portrait"),
	];
	for (value, profile, text) in profiles {
		assert_eq!(ColorProfile::from(value), profile);
		assert_eq!(profile.to_string(), text);
	}
}

#[test]
fn from_slice_without_exif_data_is_none_and_unknown_formats_fail() {
	// A JPEG with no APP1 segment has no EXIF data.
	let jpeg = [0xFF, 0xD8, 0xFF, 0xD9];
	assert_eq!(ExifMetadata::from_slice(&jpeg).unwrap(), None);

	assert!(ExifMetadata::from_slice(b"plain text, not an image").is_err());
}

#[test]
fn from_path_reads_a_file_and_reports_a_missing_one() {
	let runtime = tokio::runtime::Runtime::new().unwrap();
	let file = TempFile::new("metadata.tif", &tiff(&camera_fields()));

	let data = runtime
		.block_on(ExifMetadata::from_path(file.0.clone()))
		.unwrap()
		.expect("EXIF should be present");
	assert_eq!(data.camera_data.device_model.as_deref(), Some("EOS R5"));

	let jpeg = TempFile::new("plain.jpg", &[0xFF, 0xD8, 0xFF, 0xD9]);
	assert_eq!(
		runtime
			.block_on(ExifMetadata::from_path(jpeg.0.clone()))
			.unwrap(),
		None
	);

	let missing = file.0.with_extension("missing");
	let err = runtime
		.block_on(ExifMetadata::from_path(missing.clone()))
		.unwrap_err();
	assert!(
		err.to_string().contains(&missing.display().to_string()),
		"{err}"
	);
}

#[test]
fn offset_colon_and_leap_day_keep_the_local_calendar_date() {
	let a: MediaDate = serde_json::from_str("\"2024-02-29 23:45:00 -03:30\"").unwrap();
	let b: MediaDate = serde_json::from_str("\"2024-03-01 03:15:00 +0000\"").unwrap();
	assert_eq!(a.unix_timestamp(), b.unix_timestamp());
	assert_eq!(
		serde_json::to_value(a).unwrap(),
		"2024-02-29 23:45:00 -0330"
	);
	assert!(serde_json::from_str::<MediaDate>("\"2023-02-29 00:00:00\"").is_err());
}
