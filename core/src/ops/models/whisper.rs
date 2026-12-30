//! Whisper model management

use super::types::{ModelInfo, ModelProvider, ModelType};
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhisperModel {
	Tiny,
	Base,
	Small,
	Medium,
	Large,
}

impl WhisperModel {
	pub fn filename(&self) -> &'static str {
		match self {
			Self::Tiny => "ggml-tiny.bin",
			Self::Base => "ggml-base.bin",
			Self::Small => "ggml-small.bin",
			Self::Medium => "ggml-medium.bin",
			Self::Large => "ggml-large-v3.bin",
		}
	}

	pub fn id(&self) -> &'static str {
		match self {
			Self::Tiny => "whisper-tiny",
			Self::Base => "whisper-base",
			Self::Small => "whisper-small",
			Self::Medium => "whisper-medium",
			Self::Large => "whisper-large",
		}
	}

	pub fn display_name(&self) -> &'static str {
		match self {
			Self::Tiny => "Whisper Tiny",
			Self::Base => "Whisper Base",
			Self::Small => "Whisper Small",
			Self::Medium => "Whisper Medium",
			Self::Large => "Whisper Large",
		}
	}

	pub fn download_url(&self) -> &'static str {
		match self {
			Self::Tiny => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
			Self::Base => "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
			Self::Small => {
				"https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
			}
			Self::Medium => {
				"https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin"
			}
			Self::Large => {
				"https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin"
			}
		}
	}

	pub fn size_bytes(&self) -> u64 {
		match self {
			Self::Tiny => 75 * 1024 * 1024,     // 75 MB
			Self::Base => 142 * 1024 * 1024,    // 142 MB
			Self::Small => 466 * 1024 * 1024,   // 466 MB
			Self::Medium => 1500 * 1024 * 1024, // 1.5 GB
			Self::Large => 3100 * 1024 * 1024,  // 3.1 GB
		}
	}

	pub fn description(&self) -> &'static str {
		match self {
			Self::Tiny => "Fastest, lowest accuracy (75 MB)",
			Self::Base => "Good balance of speed and accuracy (142 MB)",
			Self::Small => "Better accuracy, slower (466 MB)",
			Self::Medium => "High accuracy, much slower (1.5 GB)",
			Self::Large => "Best accuracy, very slow (3.1 GB)",
		}
	}

	pub fn from_str(s: &str) -> Option<Self> {
		match s.to_lowercase().as_str() {
			"tiny" => Some(Self::Tiny),
			"base" => Some(Self::Base),
			"small" => Some(Self::Small),
			"medium" => Some(Self::Medium),
			"large" => Some(Self::Large),
			_ => None,
		}
	}

	pub fn all() -> Vec<Self> {
		vec![
			Self::Tiny,
			Self::Base,
			Self::Small,
			Self::Medium,
			Self::Large,
		]
	}
}

/// The Whisper models that a daemon can use.
///
/// New ones go below its own data folder. Up to 3.20 every daemon kept them in the default data
/// folder, whatever its own was, so the ones there are found too and not downloaded again.
pub struct WhisperModelManager {
	models_dir: PathBuf,
	/// The folder of the default data folder, unless that is `models_dir`
	default_dir: Option<PathBuf>,
}

impl WhisperModelManager {
	pub fn new(data_dir: &Path) -> Self {
		Self::with_default(data_dir, crate::config::default_data_dir().ok().as_deref())
	}

	fn with_default(data_dir: &Path, default_data_dir: Option<&Path>) -> Self {
		let models_dir = super::get_whisper_models_dir(data_dir);
		Self {
			default_dir: default_data_dir
				.map(super::get_whisper_models_dir)
				.filter(|default| *default != models_dir),
			models_dir,
		}
	}

	/// Where this daemon keeps a model of its own, whether it is there or not
	pub fn get_model_path(&self, model: &WhisperModel) -> PathBuf {
		self.models_dir.join(model.filename())
	}

	/// The file of a model that is ready to use, or `None` when it has to be downloaded
	pub async fn find(&self, model: &WhisperModel) -> Option<PathBuf> {
		for folder in std::iter::once(&self.models_dir).chain(&self.default_dir) {
			let path = folder.join(model.filename());
			if Self::is_whole(&path, model).await {
				return Some(path);
			}
		}
		None
	}

	/// Whether a model is ready to use
	pub async fn is_downloaded(&self, model: &WhisperModel) -> bool {
		self.find(model).await.is_some()
	}

	async fn is_whole(path: &Path, model: &WhisperModel) -> bool {
		// Verify size is reasonable (within 10% of expected)
		if let Ok(metadata) = tokio::fs::metadata(path).await {
			let actual_size = metadata.len();
			let expected_size = model.size_bytes();
			let size_diff = if actual_size > expected_size {
				actual_size - expected_size
			} else {
				expected_size - actual_size
			};
			let tolerance = expected_size / 10; // 10% tolerance

			size_diff < tolerance
		} else {
			false
		}
	}

	/// List all available models with download status
	pub async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		let mut models = Vec::new();

		for model in WhisperModel::all() {
			let downloaded = self.is_downloaded(&model).await;

			models.push(ModelInfo {
				id: model.id().to_string(),
				name: model.display_name().to_string(),
				model_type: ModelType::Whisper,
				size_bytes: model.size_bytes(),
				provider: ModelProvider::HuggingFace {
					repo: "ggerganov/whisper.cpp".to_string(),
				},
				filename: model.filename().to_string(),
				downloaded,
				description: Some(model.description().to_string()),
			});
		}

		Ok(models)
	}

	/// Deletes this daemon's own copy of a model.
	///
	/// A model of the default data folder stays and this returns an error, because the daemon
	/// that lives there may use it.
	pub async fn delete_model(&self, model: &WhisperModel) -> Result<()> {
		let path = self.get_model_path(model);
		if path.exists() {
			tokio::fs::remove_file(&path).await?;
			return Ok(());
		}
		if let Some(shared) = self.find(model).await {
			anyhow::bail!(
				"{} belongs to the default data folder. Delete it from there",
				shared.display()
			);
		}
		Ok(())
	}

	/// Get total size of all downloaded models
	pub async fn total_downloaded_size(&self) -> u64 {
		let mut total = 0u64;

		for model in WhisperModel::all() {
			if self.is_downloaded(&model).await {
				total += model.size_bytes();
			}
		}

		total
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Writes a file of the size that a model has, without its bytes.
	fn put(data_dir: &Path, model: &WhisperModel, size: u64) -> PathBuf {
		let folder = super::super::get_whisper_models_dir(data_dir);
		std::fs::create_dir_all(&folder).unwrap();
		let path = folder.join(model.filename());
		std::fs::File::create(&path).unwrap().set_len(size).unwrap();
		path
	}

	#[tokio::test]
	async fn models_of_the_default_folder_are_used_and_kept() {
		let (own, default) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
		let manager = WhisperModelManager::with_default(own.path(), Some(default.path()));
		let (tiny, base) = (WhisperModel::Tiny, WhisperModel::Base);
		assert_eq!(manager.find(&tiny).await, None);

		let shared = put(default.path(), &tiny, tiny.size_bytes());
		assert_eq!(manager.find(&tiny).await.as_ref(), Some(&shared));
		assert!(manager.list_models().await.unwrap()[0].downloaded);
		// A download that broke off is no model.
		put(default.path(), &base, 10);
		assert_eq!(manager.find(&base).await, None);

		// An own copy goes first, and only that one is deleted.
		let mine = put(own.path(), &tiny, tiny.size_bytes());
		assert_eq!(manager.find(&tiny).await.as_ref(), Some(&mine));
		manager.delete_model(&tiny).await.unwrap();
		assert!(!mine.exists());
		let error = manager.delete_model(&tiny).await.unwrap_err();
		assert!(error.to_string().contains("default data folder"), "{error}");
		assert!(shared.exists());

		// The daemon of the default folder has only one place.
		let manager = WhisperModelManager::with_default(default.path(), Some(default.path()));
		manager.delete_model(&tiny).await.unwrap();
		assert!(!shared.exists());
		manager.delete_model(&tiny).await.unwrap();
	}

	#[test]
	fn a_model_is_kept_below_the_data_folder_of_its_daemon() {
		let manager = WhisperModelManager::new(Path::new("data"));
		assert_eq!(
			manager.get_model_path(&WhisperModel::Large),
			Path::new("data")
				.join("models")
				.join("whisper")
				.join("ggml-large-v3.bin")
		);
	}
}
