use crate::{error::Error, model::FFmpegMetadata, utils::check_error};

use std::{ffi::CStr, ptr};

use time::{
	format_description::well_known::{Rfc2822, Rfc3339},
	OffsetDateTime, UtcOffset,
};

use ffmpeg_sys_next::{
	av_dict_free, av_dict_get, av_dict_iterate, av_dict_set, AVDictionary, AVDictionaryEntry,
	AV_DICT_MATCH_CASE,
};

fn parse_date(value: &str) -> Option<OffsetDateTime> {
	OffsetDateTime::parse(value, &Rfc2822)
		.or_else(|_| OffsetDateTime::parse(value, &Rfc3339))
		.ok()
		.and_then(|t| t.checked_to_offset(UtcOffset::UTC))
}

#[derive(Debug)]
pub struct FFmpegDictionary {
	dict: *mut AVDictionary,
	managed: bool,
}

impl FFmpegDictionary {
	pub(crate) fn new(av_dict: Option<&mut AVDictionary>) -> Self {
		av_dict.map_or_else(
			|| Self {
				dict: ptr::null_mut(),
				managed: true,
			},
			|ptr| Self {
				dict: ptr,
				managed: false,
			},
		)
	}

	pub(crate) fn get(&self, key: &CStr) -> Option<String> {
		if self.dict.is_null() {
			return None;
		}

		unsafe { av_dict_get(self.dict, key.as_ptr(), ptr::null(), AV_DICT_MATCH_CASE).as_ref() }
			.and_then(|entry| unsafe { entry.value.as_ref() })
			.map(|value| {
				let cstr = unsafe { CStr::from_ptr(value) };
				String::from_utf8_lossy(cstr.to_bytes()).to_string()
			})
	}

	pub(crate) fn remove(&mut self, key: &CStr) -> Result<(), Error> {
		check_error(
			unsafe {
				av_dict_set(
					&raw mut self.dict,
					key.as_ptr(),
					ptr::null(),
					AV_DICT_MATCH_CASE,
				)
			},
			"Fail to set dictionary key-value pair",
		)?;

		Ok(())
	}
}

impl Drop for FFmpegDictionary {
	fn drop(&mut self) {
		if self.managed && !self.dict.is_null() {
			unsafe { av_dict_free(&raw mut self.dict) };
			self.dict = ptr::null_mut();
		}
	}
}

impl<'a> IntoIterator for &'a FFmpegDictionary {
	type Item = (String, Option<String>);
	type IntoIter = FFmpegDictIter<'a>;

	#[inline]
	fn into_iter(self) -> FFmpegDictIter<'a> {
		FFmpegDictIter {
			dict: self.dict,
			prev: ptr::null(),
			_lifetime: std::marker::PhantomData,
		}
	}
}

pub struct FFmpegDictIter<'a> {
	dict: *mut AVDictionary,
	prev: *const AVDictionaryEntry,
	_lifetime: std::marker::PhantomData<&'a ()>,
}

impl Iterator for FFmpegDictIter<'_> {
	type Item = (String, Option<String>);

	fn next(&mut self) -> Option<(String, Option<String>)> {
		unsafe { av_dict_iterate(self.dict, self.prev).as_ref() }.and_then(|prev| {
			self.prev = prev;
			let key = unsafe { prev.key.as_ref() }.map(|key| unsafe { CStr::from_ptr(key) });
			let value =
				unsafe { prev.value.as_ref() }.map(|value| unsafe { CStr::from_ptr(value) });

			match (key, value) {
				(None, _) => None,
				(Some(key), None) => {
					Some((String::from_utf8_lossy(key.to_bytes()).to_string(), None))
				}
				(Some(key), Some(value)) => Some((
					String::from_utf8_lossy(key.to_bytes()).to_string(),
					Some(String::from_utf8_lossy(value.to_bytes()).to_string()),
				)),
			}
		})
	}
}

impl From<&FFmpegDictionary> for FFmpegMetadata {
	fn from(dict: &FFmpegDictionary) -> Self {
		let mut media_metadata = Self::default();

		for (key, value) in dict {
			if let Some(value) = value {
				match key.as_str() {
					"album" => media_metadata.album = Some(value),
					"album_artist" => media_metadata.album_artist = Some(value),
					"artist" => media_metadata.artist = Some(value),
					"comment" => media_metadata.comment = Some(value),
					"composer" => media_metadata.composer = Some(value),
					"copyright" => media_metadata.copyright = Some(value),
					"creation_time" => {
						if let Some(t) = parse_date(&value) {
							media_metadata.creation_time = Some(t);
						}
					}
					"date" => {
						if let Some(t) = parse_date(&value) {
							media_metadata.date = Some(t);
						}
					}
					"disc" => {
						if let Ok(disc) = value.parse() {
							media_metadata.disc = Some(disc);
						}
					}
					"encoder" => media_metadata.encoder = Some(value),
					"encoded_by" => media_metadata.encoded_by = Some(value),
					"filename" => media_metadata.filename = Some(value),
					"genre" => media_metadata.genre = Some(value),
					"language" => media_metadata.language = Some(value),
					"performer" => media_metadata.performer = Some(value),
					"publisher" => media_metadata.publisher = Some(value),
					"service_name" => media_metadata.service_name = Some(value),
					"service_provider" => media_metadata.service_provider = Some(value),
					"title" => media_metadata.title = Some(value),
					"track" => {
						if let Ok(track) = value.parse() {
							media_metadata.track = Some(track);
						}
					}
					"variant_bitrate" => {
						if let Ok(variant_bit_rate) = value.parse() {
							media_metadata.variant_bit_rate = Some(variant_bit_rate);
						}
					}
					_ => {
						media_metadata.custom.insert(key.clone(), value);
					}
				}
			}
		}

		media_metadata
	}
}

impl From<FFmpegDictionary> for FFmpegMetadata {
	fn from(dict: FFmpegDictionary) -> Self {
		(&dict).into()
	}
}

#[test]
fn media_dates_preserve_instants_and_subseconds() {
	let a = parse_date("Thu, 29 Feb 2024 23:00:00 +0000").unwrap();
	let b = parse_date("2024-03-01T01:00:00+02:00").unwrap();
	assert_eq!(a, b);
	assert_eq!(b.offset(), UtcOffset::UTC);
	assert_eq!(
		parse_date("2024-02-29T23:00:00.123456789Z")
			.unwrap()
			.nanosecond(),
		123_456_789
	);
	assert!(parse_date("2023-02-29T12:00:00Z").is_none());
}
