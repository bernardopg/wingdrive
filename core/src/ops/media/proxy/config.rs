//! Proxy variant configuration and presets

use crate::ops::sidecar::types::{SidecarFormat, SidecarVariant};
use serde::{Deserialize, Serialize};

/// Proxy resolution preset
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyResolution {
	/// 180p @ 15fps - Ultra-minimal for scrubbing
	Scrubbing,
	/// 240p - Ultra-low for instant preview
	UltraLow,
	/// 480p - Quick preview
	Quick,
	/// 720p - Editing workflow
	Editing,
}

impl ProxyResolution {
	pub fn height(&self) -> u32 {
		match self {
			Self::Scrubbing => 180,
			Self::UltraLow => 240,
			Self::Quick => 480,
			Self::Editing => 720,
		}
	}

	pub fn framerate(&self) -> Option<u32> {
		match self {
			Self::Scrubbing => Some(15), // Reduced framerate for scrubbing
			_ => None,                   // Use original framerate
		}
	}

	pub fn crf(&self) -> u32 {
		match self {
			Self::Scrubbing => 33,
			Self::UltraLow => 30,
			Self::Quick => 26,
			Self::Editing => 23,
		}
	}

	pub fn audio_bitrate(&self) -> u32 {
		match self {
			Self::Scrubbing => 32, // kbps
			Self::UltraLow => 48,
			Self::Quick => 96,
			Self::Editing => 128,
		}
	}

	pub fn audio_sample_rate(&self) -> u32 {
		match self {
			Self::Scrubbing | Self::UltraLow => 22050, // Reduced for smaller size
			Self::Quick | Self::Editing => 44100,      // Standard
		}
	}

	pub fn variant_name(&self) -> &'static str {
		match self {
			Self::Scrubbing => "proxy_scrub",
			Self::UltraLow => "proxy_ultra",
			Self::Quick => "proxy_quick",
			Self::Editing => "proxy_edit",
		}
	}

	pub fn as_str(&self) -> &'static str {
		match self {
			Self::Scrubbing => "scrubbing",
			Self::UltraLow => "ultra_low",
			Self::Quick => "quick",
			Self::Editing => "editing",
		}
	}
}

/// Configuration for a single proxy variant
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyVariantConfig {
	pub resolution: ProxyResolution,
	pub variant: SidecarVariant,
}

impl ProxyVariantConfig {
	pub fn new(resolution: ProxyResolution) -> Self {
		Self {
			resolution,
			variant: SidecarVariant::new(resolution.variant_name()),
		}
	}

	pub fn format(&self) -> SidecarFormat {
		SidecarFormat::Mp4
	}
}

/// Standard proxy variants
pub struct ProxyVariants;

impl ProxyVariants {
	/// Scrubbing proxy - 180p @ 15fps (fast generation, tiny size)
	pub fn scrubbing() -> ProxyVariantConfig {
		ProxyVariantConfig::new(ProxyResolution::Scrubbing)
	}

	/// Ultra-low proxy - 240p (instant preview)
	pub fn ultra_low() -> ProxyVariantConfig {
		ProxyVariantConfig::new(ProxyResolution::UltraLow)
	}

	/// Quick proxy - 480p (desktop preview)
	pub fn quick() -> ProxyVariantConfig {
		ProxyVariantConfig::new(ProxyResolution::Quick)
	}

	/// Editing proxy - 720p (professional workflow)
	pub fn editing() -> ProxyVariantConfig {
		ProxyVariantConfig::new(ProxyResolution::Editing)
	}

	/// Default variants for auto-generation
	pub fn defaults() -> Vec<ProxyVariantConfig> {
		vec![Self::scrubbing()] // Only scrubbing proxy by default
	}

	/// All standard variants
	pub fn all() -> Vec<ProxyVariantConfig> {
		vec![
			Self::scrubbing(),
			Self::ultra_low(),
			Self::quick(),
			Self::editing(),
		]
	}
}

/// Configuration for proxy generation job
#[derive(Debug, Clone, Serialize)]
pub struct ProxyJobConfig {
	/// Proxy variants to generate
	pub variants: Vec<ProxyVariantConfig>,

	/// Makes proxies again that exist already
	pub regenerate: bool,

	/// Use a hardware encoder when one works on this device
	pub use_hardware_accel: bool,
}

impl<'de> Deserialize<'de> for ProxyJobConfig {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		// Jobs stored up to 3.20 have a fourth field, a preset that nothing read. MessagePack
		// has no field names, so it must be taken out of the way.
		#[derive(Deserialize)]
		struct Stored {
			variants: Vec<ProxyVariantConfig>,
			regenerate: bool,
			use_hardware_accel: bool,
			#[serde(default, rename = "preset")]
			_preset: serde::de::IgnoredAny,
		}
		let stored = Stored::deserialize(deserializer)?;
		Ok(Self {
			variants: stored.variants,
			regenerate: stored.regenerate,
			use_hardware_accel: stored.use_hardware_accel,
		})
	}
}

impl Default for ProxyJobConfig {
	fn default() -> Self {
		Self {
			variants: ProxyVariants::defaults(),
			regenerate: false,
			use_hardware_accel: true,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_proxy_resolutions() {
		let scrub = ProxyResolution::Scrubbing;
		assert_eq!(scrub.height(), 180);
		assert_eq!(scrub.framerate(), Some(15));
		assert_eq!(scrub.crf(), 33);
		assert_eq!(scrub.audio_bitrate(), 32);

		let quick = ProxyResolution::Quick;
		assert_eq!(quick.height(), 480);
		assert_eq!(quick.framerate(), None); // Use original
		assert_eq!(quick.crf(), 26);
	}

	#[test]
	fn test_defaults() {
		let defaults = ProxyVariants::defaults();
		assert_eq!(defaults.len(), 1);
		assert_eq!(defaults[0].resolution, ProxyResolution::Scrubbing);
	}

	#[test]
	fn every_resolution_has_its_encoding_settings_and_variant_name() {
		for (resolution, height, crf, audio, rate, variant, name) in [
			(
				ProxyResolution::Scrubbing,
				180,
				33,
				32,
				22050,
				"proxy_scrub",
				"scrubbing",
			),
			(
				ProxyResolution::UltraLow,
				240,
				30,
				48,
				22050,
				"proxy_ultra",
				"ultra_low",
			),
			(
				ProxyResolution::Quick,
				480,
				26,
				96,
				44100,
				"proxy_quick",
				"quick",
			),
			(
				ProxyResolution::Editing,
				720,
				23,
				128,
				44100,
				"proxy_edit",
				"editing",
			),
		] {
			assert_eq!(resolution.height(), height);
			assert_eq!(resolution.crf(), crf);
			assert_eq!(resolution.audio_bitrate(), audio);
			assert_eq!(resolution.audio_sample_rate(), rate);
			assert_eq!(resolution.variant_name(), variant);
			assert_eq!(resolution.as_str(), name);
			// The wire name is the same as the display name.
			assert_eq!(serde_json::to_value(resolution).unwrap(), name);
			let config = ProxyVariantConfig::new(resolution);
			assert_eq!(config.variant.as_str(), variant);
			assert_eq!(config.format(), SidecarFormat::Mp4);
		}
		assert_eq!(ProxyResolution::Editing.framerate(), None);
		assert_eq!(ProxyResolution::UltraLow.framerate(), None);
	}

	#[test]
	fn standard_variants_and_job_defaults() {
		let all: Vec<_> = ProxyVariants::all()
			.into_iter()
			.map(|v| v.resolution)
			.collect();
		assert_eq!(
			all,
			[
				ProxyResolution::Scrubbing,
				ProxyResolution::UltraLow,
				ProxyResolution::Quick,
				ProxyResolution::Editing,
			]
		);
		assert_eq!(ProxyVariants::quick().resolution, ProxyResolution::Quick);
		assert_eq!(
			ProxyVariants::editing().resolution,
			ProxyResolution::Editing
		);
		assert_eq!(
			ProxyVariants::ultra_low().resolution,
			ProxyResolution::UltraLow
		);

		let config = ProxyJobConfig::default();
		assert_eq!(config.variants.len(), 1);
		assert!(!config.regenerate);
		assert!(config.use_hardware_accel);
	}
}
