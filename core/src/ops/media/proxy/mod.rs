//! Proxy generation system
//!
//! Generates lower-resolution proxy videos for smooth playback, timeline scrubbing,
//! and editing workflows. Operates as both a processor (for responder) and a job
//! (for batch operations).

pub mod action;
mod config;
mod error;
mod generator;
mod hardware;
pub mod job;
pub mod processor;
mod state;

pub use action::GenerateProxyAction;
pub use config::{ProxyJobConfig, ProxyResolution, ProxyVariantConfig, ProxyVariants};
pub use error::{ProxyError, ProxyResult};
pub use generator::{ProxyGenerator, ProxyInfo};
pub(crate) use hardware::Encoders;
pub use hardware::HardwareAccel;
pub use job::ProxyJob;
pub use processor::ProxyProcessor;
pub use state::{ProxyPhase, ProxyState};

use crate::library::Library;
use crate::ops::sidecar::types::SidecarKind;
use generator::SOFTWARE_ENCODER;
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, warn};
use uuid::Uuid;

/// Generate proxy for a single video file
///
/// This function generates proxy variants for a single file and registers
/// them as sidecars. Used by both ProxyProcessor (responder) and
/// ProxyJob (batch operations).
///
/// # Arguments
/// * `library` - The library context
/// * `content_uuid` - The UUID of the content identity
/// * `video_path` - The filesystem path to the video file
/// * `variants` - The proxy variants to generate
/// * `use_hardware_accel` - Whether to use a hardware encoder when one works on this device
/// * `regenerate` - Makes proxies again that exist already
/// * `log` - Gets a line for each encoder that is used, before it starts
///
/// # Returns
/// Number of proxies successfully generated
pub async fn generate_proxy_for_file(
	library: &Arc<Library>,
	content_uuid: &Uuid,
	video_path: &Path,
	variants: &[ProxyVariantConfig],
	use_hardware_accel: bool,
	regenerate: bool,
	log: &(dyn Fn(String) + Send + Sync),
) -> ProxyResult<usize> {
	// Get sidecar manager
	let sidecar_manager = library
		.core_context()
		.get_sidecar_manager()
		.await
		.ok_or_else(|| ProxyError::other("SidecarManager not available"))?;

	let mut generated_count = 0;

	for variant_config in variants {
		let Some(draft) = sidecar_manager
			.begin(
				library,
				content_uuid,
				&SidecarKind::Proxy,
				&variant_config.variant,
				&variant_config.format(),
				regenerate,
			)
			.await
			.map_err(|e| ProxyError::other(format!("Failed to start: {e:#}")))?
		else {
			debug!(
				"Proxy already exists for {}: {}",
				content_uuid,
				variant_config.variant.as_str()
			);
			continue;
		};

		let encoders = use_hardware_accel.then(|| sidecar_manager.encoders());
		match encode(variant_config, video_path, &draft.path(), encoders, log).await {
			Ok(proxy_info) => {
				if let Err(e) = sidecar_manager.publish(library, draft).await {
					warn!(
						"Failed to store proxy {}: {:#}",
						variant_config.variant.as_str(),
						e
					);
				} else {
					debug!(
						"✓ Generated proxy {}: {} MB in {}s ({:.1}× realtime)",
						variant_config.variant.as_str(),
						proxy_info.size_bytes / (1024 * 1024),
						proxy_info.encoding_time_secs,
						proxy_info.average_speed_multiplier
					);
					generated_count += 1;
				}
			}
			Err(e) => {
				warn!(
					"Failed to generate proxy {} for {}: {}",
					variant_config.variant.as_str(),
					video_path.display(),
					e
				);
				sidecar_manager.abandon(library, draft).await;
			}
		}
	}

	Ok(generated_count)
}

/// Makes one proxy, with the hardware among `encoders` when some of it works.
///
/// Hardware that passed its check can still fail in the middle of a video: a driver stops, or
/// another app takes the last session that a card allows. The processor starts that video over.
async fn encode(
	variant: &ProxyVariantConfig,
	video: &Path,
	output: &Path,
	encoders: Option<&Encoders>,
	log: &(dyn Fn(String) + Send + Sync),
) -> ProxyResult<ProxyInfo> {
	let name = variant.variant.as_str();
	let hardware = match encoders {
		Some(encoders) => encoders.working().await,
		None => None,
	};
	let software = ProxyGenerator::new(variant.clone(), None);
	if let (Some(encoders), Some(hardware)) = (encoders, hardware) {
		let encoder = hardware.encoder_name();
		log(format!("Encoding {name} with {encoder}"));
		let made = ProxyGenerator::new(variant.clone(), Some(hardware))
			.generate(video, output)
			.await;
		let Err(error @ ProxyError::FFmpegProcessFailed(_)) = made else {
			return made;
		};
		log(format!("{encoder} failed: {error}"));
		log(format!("Encoding {name} again with {SOFTWARE_ENCODER}"));
		let made = software.generate(video, output).await;
		// When the processor fails too, the video is at fault.
		if made.is_ok() {
			encoders.failed(hardware).await;
		}
		return made;
	}
	log(format!("Encoding {name} with {SOFTWARE_ENCODER}"));
	software.generate(video, output).await
}
