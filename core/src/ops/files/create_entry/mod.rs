//! # Create files and links
//!
//! `files.createFile` makes an empty file, `files.createFromTemplate` a copy of
//! a file from the templates folder, and `files.createSymlink` a symbolic link,
//! the entries a file manager creates besides folders. All of them refuse
//! to replace an existing name, because the frontend picks a free name from
//! a listing that can be stale by the time the action runs. Files and
//! templates can also be created in a folder of a mounted cloud volume;
//! links only on this device. Remote devices need their own daemon to write.
//!
//! ## Example
//! ```rust,ignore
//! let input = CreateFileInput { parent: WingPath::local("/home/me"), name: "notes.txt".into() };
//! let output = CreateFileAction::from_input(input)?.execute(library, context).await?;
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::context::CoreContext;
use crate::domain::addressing::WingPath;
use crate::infra::action::{error::ActionError, LibraryAction, ValidationResult};
use crate::ops::files::rename::validation::validate_filename;

/// Input for creating an empty file
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateFileInput {
	/// Directory that receives the file
	pub parent: WingPath,
	/// Name of the new file
	pub name: String,
}

/// Output from creating a file or link
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateEntryOutput {
	/// Path of the created entry
	pub path: WingPath,
	/// Operation that `files.undo` takes to remove the entry again, unless
	/// its creation could not be journaled.
	#[serde(default)]
	pub undo_id: Option<uuid::Uuid>,
}

/// Input for creating a file from a template
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateFromTemplateInput {
	/// Template file to copy, usually listed by `files.templates`
	pub template: WingPath,
	/// Directory that receives the copy
	pub parent: WingPath,
	/// Name of the new file
	pub name: String,
}

/// Input for creating a symbolic link
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateSymlinkInput {
	/// Existing file or folder the link points to
	pub target: WingPath,
	/// Directory that receives the link
	pub parent: WingPath,
	/// Name of the new link
	pub name: String,
}

/// Action for creating an empty file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFileAction {
	input: CreateFileInput,
}

/// Action for creating a file from a template
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFromTemplateAction {
	input: CreateFromTemplateInput,
}

/// Action for creating a symbolic link
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSymlinkAction {
	input: CreateSymlinkInput,
}

fn local_dir<'a>(path: &'a WingPath, field: &str) -> Result<&'a Path, ActionError> {
	let invalid = |message: &str| ActionError::Validation {
		field: field.to_string(),
		message: message.to_string(),
	};
	if !path.is_local() {
		return Err(invalid("Only folders on this device can be written"));
	}
	path.as_local_path()
		.ok_or_else(|| invalid("Only folders on this device can be written"))
}

fn validate_name(name: &str) -> Result<(), ActionError> {
	validate_filename(name).map_err(|e| ActionError::Validation {
		field: "name".to_string(),
		message: e.to_string(),
	})
}

fn creation_error(error: std::io::Error, path: &Path) -> ActionError {
	if error.kind() == std::io::ErrorKind::AlreadyExists {
		ActionError::Validation {
			field: "name".to_string(),
			message: format!("{} already exists", path.display()),
		}
	} else {
		ActionError::Internal(format!("Failed to create {}: {error}", path.display()))
	}
}

/// Journals a created entry so `files.undo` can remove it while it is unchanged.
async fn journal_created(library: &crate::library::Library, path: &Path) -> Option<uuid::Uuid> {
	crate::ops::files::journal::record_created(library.jobs().database().conn(), "create", path)
		.await
}

/// Creates `path` as an empty file, failing if anything already has that name.
pub async fn create_empty_file(path: &Path) -> Result<(), ActionError> {
	tokio::fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(path)
		.await
		.map(|_| ())
		.map_err(|e| creation_error(e, path))
}

/// Copies `template` to `path`, failing if anything already has that name.
///
/// The copy keeps the template's permissions, so an executable script template
/// stays executable. A copy that fails halfway is removed.
pub async fn copy_template(template: &Path, path: &Path) -> Result<(), ActionError> {
	let read_error = |error: std::io::Error| {
		ActionError::Internal(format!("Failed to read {}: {error}", template.display()))
	};
	let metadata = tokio::fs::metadata(template).await.map_err(read_error)?;
	if !metadata.is_file() {
		return Err(ActionError::Validation {
			field: "template".to_string(),
			message: format!("{} is not a file", template.display()),
		});
	}
	let mut source = tokio::fs::File::open(template).await.map_err(read_error)?;

	let mut destination = tokio::fs::OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(path)
		.await
		.map_err(|e| creation_error(e, path))?;

	let copied = async {
		tokio::io::copy(&mut source, &mut destination).await?;
		destination.sync_all().await?;
		tokio::fs::set_permissions(path, metadata.permissions()).await
	}
	.await;

	if let Err(error) = copied {
		let _ = tokio::fs::remove_file(path).await;
		return Err(ActionError::Internal(format!(
			"Failed to create {}: {error}",
			path.display()
		)));
	}
	Ok(())
}

/// Creates a symbolic link at `link` pointing to `target`.
pub async fn create_link(target: &Path, link: &Path) -> Result<(), ActionError> {
	#[cfg(unix)]
	let result = tokio::fs::symlink(target, link).await;
	#[cfg(windows)]
	let result = if tokio::fs::metadata(target).await.is_ok_and(|m| m.is_dir()) {
		tokio::fs::symlink_dir(target, link).await
	} else {
		tokio::fs::symlink_file(target, link).await
	};
	result.map_err(|e| creation_error(e, link))
}

/// Creates `name` in a cloud folder from `template`, or empty without one.
///
/// Cloud entries are not journaled: undo works on local paths only.
async fn create_in_cloud(
	context: &CoreContext,
	parent: &WingPath,
	name: &str,
	template: Option<&Path>,
) -> Result<CreateEntryOutput, ActionError> {
	let target = parent.join(name);
	let (backend, remote) = crate::ops::cloud_sync::resolve_remote(context, &target)
		.await
		.map_err(|message| ActionError::Validation {
			field: "parent".to_string(),
			message,
		})?;
	// The upload replaces a file, so without an answer there is none.
	let taken = backend.exists(&remote).await;
	if taken.map_err(|e| ActionError::Internal(format!("Failed to create {name}: {e}")))? {
		return Err(ActionError::Validation {
			field: "name".to_string(),
			message: format!("{name} already exists"),
		});
	}
	let written = match template {
		Some(template) => backend.write_from_file(&remote, template).await.map(|_| ()),
		None => backend.write(&remote, bytes::Bytes::new()).await,
	};
	written.map_err(|e| ActionError::Internal(format!("Failed to create {name}: {e}")))?;
	Ok(CreateEntryOutput {
		path: target,
		undo_id: None,
	})
}

impl LibraryAction for CreateFileAction {
	type Input = CreateFileInput;
	type Output = CreateEntryOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		validate_name(&self.input.name)?;
		if !self.input.parent.is_cloud() {
			local_dir(&self.input.parent, "parent")?;
		}
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		if self.input.parent.is_cloud() {
			return create_in_cloud(&context, &self.input.parent, &self.input.name, None).await;
		}
		let parent = local_dir(&self.input.parent, "parent")?;
		create_empty_file(&parent.join(&self.input.name)).await?;
		Ok(CreateEntryOutput {
			path: self.input.parent.join(&self.input.name),
			undo_id: journal_created(&library, &parent.join(&self.input.name)).await,
		})
	}

	fn action_kind(&self) -> &'static str {
		"files.createFile"
	}
}

impl LibraryAction for CreateFromTemplateAction {
	type Input = CreateFromTemplateInput;
	type Output = CreateEntryOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		validate_name(&self.input.name)?;
		if !self.input.parent.is_cloud() {
			local_dir(&self.input.parent, "parent")?;
		}
		local_dir(&self.input.template, "template")?;
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let template = local_dir(&self.input.template, "template")?;
		if self.input.parent.is_cloud() {
			return create_in_cloud(
				&context,
				&self.input.parent,
				&self.input.name,
				Some(template),
			)
			.await;
		}
		let parent = local_dir(&self.input.parent, "parent")?;
		copy_template(template, &parent.join(&self.input.name)).await?;
		Ok(CreateEntryOutput {
			path: self.input.parent.join(&self.input.name),
			undo_id: journal_created(&library, &parent.join(&self.input.name)).await,
		})
	}

	fn action_kind(&self) -> &'static str {
		"files.createFromTemplate"
	}
}

impl LibraryAction for CreateSymlinkAction {
	type Input = CreateSymlinkInput;
	type Output = CreateEntryOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		validate_name(&self.input.name)?;
		local_dir(&self.input.parent, "parent")?;
		let target = local_dir(&self.input.target, "target")?;
		if tokio::fs::symlink_metadata(target).await.is_err() {
			return Err(ActionError::Validation {
				field: "target".to_string(),
				message: format!("{} does not exist", target.display()),
			});
		}
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let parent = local_dir(&self.input.parent, "parent")?;
		let target: PathBuf = local_dir(&self.input.target, "target")?.to_path_buf();
		create_link(&target, &parent.join(&self.input.name)).await?;
		Ok(CreateEntryOutput {
			path: self.input.parent.join(&self.input.name),
			undo_id: journal_created(&library, &parent.join(&self.input.name)).await,
		})
	}

	fn action_kind(&self) -> &'static str {
		"files.createSymlink"
	}
}

crate::register_library_action!(CreateFileAction, "files.createFile");
crate::register_library_action!(CreateFromTemplateAction, "files.createFromTemplate");
crate::register_library_action!(CreateSymlinkAction, "files.createSymlink");

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn empty_file_is_created_once() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("Untitled File");
		create_empty_file(&path).await.unwrap();
		assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);

		std::fs::write(&path, "kept").unwrap();
		let error = create_empty_file(&path).await.unwrap_err();
		assert!(matches!(error, ActionError::Validation { .. }), "{error:?}");
		assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept");
	}

	#[tokio::test]
	async fn template_is_copied_once_with_its_contents() {
		let dir = tempfile::tempdir().unwrap();
		let template = dir.path().join("Letter.odt");
		std::fs::write(&template, "template body").unwrap();
		let path = dir.path().join("Letter 2.odt");

		copy_template(&template, &path).await.unwrap();
		assert_eq!(std::fs::read_to_string(&path).unwrap(), "template body");

		std::fs::write(&path, "kept").unwrap();
		let error = copy_template(&template, &path).await.unwrap_err();
		assert!(matches!(error, ActionError::Validation { .. }), "{error:?}");
		assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn template_keeps_its_permissions() {
		use std::os::unix::fs::PermissionsExt;

		let dir = tempfile::tempdir().unwrap();
		let template = dir.path().join("script.sh");
		std::fs::write(&template, "#!/bin/sh\n").unwrap();
		std::fs::set_permissions(&template, std::fs::Permissions::from_mode(0o755)).unwrap();
		let path = dir.path().join("new script.sh");

		copy_template(&template, &path).await.unwrap();
		let mode = std::fs::metadata(&path).unwrap().permissions().mode();
		assert_eq!(mode & 0o777, 0o755);
	}

	#[tokio::test]
	async fn a_folder_is_not_a_template() {
		let dir = tempfile::tempdir().unwrap();
		let error = copy_template(dir.path(), &dir.path().join("copy"))
			.await
			.unwrap_err();
		assert!(matches!(error, ActionError::Validation { .. }), "{error:?}");
		assert!(!dir.path().join("copy").exists());
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn link_points_to_target_and_never_replaces() {
		let dir = tempfile::tempdir().unwrap();
		let target = dir.path().join("docs");
		std::fs::create_dir(&target).unwrap();
		let link = dir.path().join("docs (link)");
		create_link(&target, &link).await.unwrap();
		assert_eq!(std::fs::read_link(&link).unwrap(), target);

		let error = create_link(&target, &link).await.unwrap_err();
		assert!(matches!(error, ActionError::Validation { .. }), "{error:?}");
	}

	#[test]
	fn remote_paths_are_rejected() {
		let remote = WingPath::Physical {
			device_slug: "another-device".into(),
			path: "/home/me".into(),
		};
		assert!(local_dir(&remote, "parent").is_err());
		assert!(local_dir(&WingPath::local("/home/me"), "parent").is_ok());
	}

	#[tokio::test]
	async fn missing_parent_and_template_return_errors_without_creating_files() {
		let dir = tempfile::tempdir().unwrap();
		let destination = dir.path().join("missing/notes.txt");
		assert!(matches!(
			create_empty_file(&destination).await,
			Err(ActionError::Internal(_))
		));
		assert!(!destination.exists());
		let destination = dir.path().join("copy.txt");
		assert!(matches!(
			copy_template(&dir.path().join("missing"), &destination).await,
			Err(ActionError::Internal(_))
		));
		assert!(!destination.exists());
	}

	#[tokio::test]
	async fn concurrent_creators_cannot_replace_the_winning_file() {
		let dir = tempfile::tempdir().unwrap();
		let destination = dir.path().join("notes.txt");
		let (first, second) = tokio::join!(
			create_empty_file(&destination),
			create_empty_file(&destination)
		);
		let error = match (first, second) {
			(Ok(()), Err(error)) | (Err(error), Ok(())) => error,
			other => panic!("expected exactly one successful creator: {other:?}"),
		};
		assert!(matches!(error, ActionError::Validation { field, .. } if field == "name"));
		assert_eq!(tokio::fs::metadata(destination).await.unwrap().len(), 0);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn creation_conflicts_preserve_directories_and_dangling_links() {
		let dir = tempfile::tempdir().unwrap();
		let template = dir.path().join("template");
		tokio::fs::write(&template, b"template body").await.unwrap();
		let directory = dir.path().join("folder");
		tokio::fs::create_dir(&directory).await.unwrap();
		let link = dir.path().join("dangling");
		let missing = dir.path().join("missing");
		tokio::fs::symlink(&missing, &link).await.unwrap();
		for destination in [&directory, &link] {
			for result in [
				create_empty_file(destination).await,
				copy_template(&template, destination).await,
				create_link(&template, destination).await,
			] {
				assert!(
					matches!(result, Err(ActionError::Validation { field, .. }) if field == "name")
				);
			}
		}
		assert!(directory.is_dir());
		assert_eq!(tokio::fs::read_link(link).await.unwrap(), missing);
		assert!(!missing.exists());
		assert_eq!(tokio::fs::read(template).await.unwrap(), b"template body");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn file_creation_and_template_copy_preserve_non_utf8_names() {
		use std::os::unix::ffi::OsStrExt;

		let dir = tempfile::tempdir().unwrap();
		let source = dir.path().join(std::ffi::OsStr::from_bytes(b"source\xff"));
		let destination = dir.path().join(std::ffi::OsStr::from_bytes(b"copy\xfe"));
		create_empty_file(&source).await.unwrap();
		tokio::fs::write(&source, b"binary name").await.unwrap();
		copy_template(&source, &destination).await.unwrap();
		assert_eq!(tokio::fs::read(destination).await.unwrap(), b"binary name");
	}

	#[test]
	fn invalid_names_and_nonphysical_parents_keep_the_validation_field() {
		for name in ["", ".", "..", "../escape", "a\\b", "nul\0", "bad:name"] {
			assert!(
				matches!(validate_name(name), Err(ActionError::Validation { field, .. }) if field == "name"),
				"{name:?}"
			);
		}
		for path in [
			WingPath::content(uuid::Uuid::nil()),
			WingPath::from_uri("s3://bucket/key").unwrap(),
			WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/ocr/default.json")
				.unwrap(),
		] {
			for field in ["parent", "template", "target"] {
				assert!(
					matches!(local_dir(&path, field), Err(ActionError::Validation { field: actual, .. }) if actual == field)
				);
			}
		}
	}
}
