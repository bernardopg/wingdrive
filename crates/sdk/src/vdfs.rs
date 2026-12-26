//! VDFS operations - files, queries, models, tags, collections
//!
//! `open`, `read_file` and `list_directory` work on the folders that the user gave to the
//! extension. Everything else is a stub for type-checking and panics when it is called.

use crate::types::*;
use serde::{de::DeserializeOwned, Serialize};

/// Bytes read per call. Below the default answer limit of the host.
const READ_BYTES: usize = 256 * 1024;

/// A file that is open for reading. It ends with the run of the job, so keep the path in the
/// state of the job and not the file.
pub struct OpenFile {
	handle: i64,
}

impl OpenFile {
	/// The size of the file when it was opened
	pub fn size(&self) -> Result<u64> {
		crate::ffi::file_size(self.handle)
	}

	/// Reads into `buffer` and returns the number of bytes, 0 at the end of the file.
	///
	/// A buffer larger than `max_response_bytes` in the manifest ends the job.
	pub fn read_at(&self, offset: u64, buffer: &mut [u8]) -> Result<usize> {
		crate::ffi::read_file(self.handle, offset, buffer)
	}
}

impl Drop for OpenFile {
	fn drop(&mut self) {
		crate::ffi::close_file(self.handle);
	}
}

/// An entry of a listed folder
#[derive(Debug, Clone)]
pub struct DirectoryEntry {
	/// The file name with its extension
	pub name: String,
	/// The path to open or list it with
	pub path: String,
	pub kind: EntryKind,
	/// Size in bytes
	pub size: u64,
}

/// The part of the host's `File` that a listing needs. Its `name` has no extension, so the
/// name comes from the path.
#[derive(serde::Deserialize)]
struct ListedFile {
	wing_path: ListedPath,
	kind: EntryKind,
	size: u64,
}

#[derive(serde::Deserialize)]
struct ListedPath {
	#[serde(rename = "Physical")]
	physical: PhysicalPath,
}

#[derive(serde::Deserialize)]
struct PhysicalPath {
	path: String,
}

impl From<ListedFile> for DirectoryEntry {
	fn from(file: ListedFile) -> Self {
		let path = file.wing_path.physical.path;
		Self {
			// The guest does not know the separator of the host.
			name: path.rsplit(['/', '\\']).next().unwrap_or_default().into(),
			path,
			kind: file.kind,
			size: file.size,
		}
	}
}

/// VDFS context for querying and manipulating data
pub struct VdfsContext;

impl VdfsContext {
	/// Opens a file inside the folders that the user gave to the extension.
	///
	/// The manifest needs `vdfs.read`. The path is absolute. Any other file, also one behind a
	/// link, gives [`Error::PermissionDenied`].
	pub fn open(&self, path: &str) -> Result<OpenFile> {
		crate::ffi::open_file(path).map(|handle| OpenFile { handle })
	}

	/// Reads a whole file into memory, 256 KiB per call. Use [`Self::open`] for a large one.
	pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
		let file = self.open(path)?;
		let mut content = Vec::new();
		let mut chunk = vec![0; READ_BYTES];
		loop {
			match file.read_at(content.len() as u64, &mut chunk)? {
				0 => return Ok(content),
				read => content.extend_from_slice(&chunk[..read]),
			}
		}
	}

	/// Lists a folder, sorted by name. Returns its first 1000 entries, without hidden ones.
	///
	/// The manifest needs `query:files.directory_listing`.
	pub fn list_directory(&self, path: &str) -> Result<Vec<DirectoryEntry>> {
		let mut answer = crate::ffi::call(
			"query:files.directory_listing",
			&serde_json::json!({
				"path": { "Physical": { "device_slug": "local", "path": path } },
				"limit": null,
				"include_hidden": false,
				"sort_by": "name",
				"folders_first": false,
			}),
		)?;
		let files: Vec<ListedFile> = serde_json::from_value(answer["files"].take())
			.map_err(|e| Error::Deserialization(e.to_string()))?;
		Ok(files.into_iter().map(Into::into).collect())
	}

	/// Query entries (files/directories)
	pub fn query_entries(&self) -> EntryQuery {
		EntryQuery::default()
	}

	/// Get a specific entry by UUID
	pub async fn get_entry(&self, uuid: Uuid) -> Result<Entry> {
		panic!("WASM host call not implemented")
	}

	/// Query extension models
	pub fn query_models<T: ExtensionModel>(&self) -> ModelQuery<T> {
		ModelQuery {
			_phantom: std::marker::PhantomData,
		}
	}

	/// Get model scoped to content_identity
	pub async fn get_model_by_content<T: ExtensionModel>(&self, content_uuid: Uuid) -> Result<T> {
		panic!("WASM host call")
	}

	/// Create model scoped to content_identity
	pub async fn create_model_for_content<T: ExtensionModel>(
		&self,
		content_uuid: Uuid,
		model: T,
	) -> Result<()> {
		panic!("WASM host call")
	}

	/// Update model scoped to content
	pub async fn update_model_by_content<T: ExtensionModel, F>(
		&self,
		content_uuid: Uuid,
		f: F,
	) -> Result<()>
	where
		F: FnOnce(T) -> Result<T>,
	{
		panic!("WASM host call")
	}

	/// Create standalone model
	pub async fn create_model<T: ExtensionModel>(&self, model: T) -> Result<()> {
		panic!("WASM host call")
	}

	/// Get standalone model by UUID
	pub async fn get_model<T: ExtensionModel>(&self, uuid: Uuid) -> Result<T> {
		panic!("WASM host call")
	}

	/// Update standalone model
	pub async fn update_model<T: ExtensionModel, F>(&self, uuid: Uuid, f: F) -> Result<()>
	where
		F: FnOnce(T) -> Result<T>,
	{
		panic!("WASM host call")
	}

	/// Add tag to content (all entries with this content get the tag)
	pub async fn add_tag_to_content(&self, content_uuid: Uuid, tag: &str) -> Result<()> {
		panic!("WASM host call")
	}

	/// Add tag to model
	pub async fn add_tag_to_model(&self, model_uuid: Uuid, tag: &str) -> Result<()> {
		panic!("WASM host call")
	}

	/// Add tag to specific entry
	pub async fn add_tag(&self, metadata_id: i32, tag: &str) -> Result<()> {
		panic!("WASM host call")
	}

	/// Update custom field in UserMetadata
	pub async fn update_custom_field<T: Serialize>(
		&self,
		entry_uuid: Uuid,
		field: &str,
		value: T,
	) -> Result<()> {
		panic!("WASM host call")
	}

	/// Check if entry is in user-granted scope
	pub fn in_granted_scope(&self, path: &str) -> bool {
		panic!("WASM host call")
	}
}

/// Entry query builder
#[derive(Default)]
pub struct EntryQuery {
	// Query state
}

impl EntryQuery {
	pub fn in_location(self, path: impl Into<String>) -> Self {
		panic!("Build query")
	}

	pub fn of_type<T>(self) -> Self {
		panic!("Filter by type")
	}

	pub fn where_content_id(self, content_uuid: Uuid) -> Self {
		panic!("Filter by content")
	}

	pub fn on_this_device(self) -> Self {
		panic!("Filter to local entries")
	}

	pub fn with_tag(self, tag: &str) -> Self {
		panic!("Filter by tag")
	}

	pub fn with_sidecar(self, kind: &str) -> Self {
		panic!("Filter by sidecar existence")
	}

	pub fn where_metadata(self, field: &str, predicate: FieldPredicate) -> Self {
		panic!("Filter by metadata field")
	}

	pub async fn first(self) -> Result<Option<Entry>> {
		panic!("Execute query")
	}

	pub async fn collect(self) -> Result<Vec<Entry>> {
		panic!("Execute query")
	}

	pub fn map<F, T>(self, f: F) -> MappedQuery<T>
	where
		F: Fn(Entry) -> T,
	{
		panic!("Map results")
	}
}

/// Mapped query results
pub struct MappedQuery<T> {
	_phantom: std::marker::PhantomData<T>,
}

impl<T> MappedQuery<T> {
	pub async fn collect(self) -> Result<Vec<T>> {
		panic!("Execute and map")
	}
}

/// Model query builder
pub struct ModelQuery<T> {
	_phantom: std::marker::PhantomData<T>,
}

impl<T: ExtensionModel> ModelQuery<T> {
	pub fn where_field(self, field: &str, predicate: FieldPredicate) -> Self {
		panic!("Filter by field")
	}

	pub fn where_json_field(self, path: &str, predicate: FieldPredicate) -> Self {
		panic!("Filter by JSON field")
	}

	pub fn search_semantic(self, field: &str, query: SemanticQuery) -> Self {
		panic!("Semantic search")
	}

	pub async fn first(self) -> Result<Option<T>> {
		panic!("Execute query")
	}

	pub async fn collect(self) -> Result<Vec<T>> {
		panic!("Execute query")
	}
}

/// Field predicate for queries
pub enum FieldPredicate {
	Equals(serde_json::Value),
	Contains(String),
	IsNotNull,
}

pub fn equals<T: Serialize>(value: T) -> FieldPredicate {
	FieldPredicate::Equals(serde_json::to_value(value).unwrap())
}

pub fn contains(value: impl Into<String>) -> FieldPredicate {
	FieldPredicate::Contains(value.into())
}

pub fn is_not_null() -> FieldPredicate {
	FieldPredicate::IsNotNull
}

/// Semantic query
pub enum SemanticQuery {
	SimilarTo(String),
}

pub fn similar_to(query: impl Into<String>) -> SemanticQuery {
	SemanticQuery::SimilarTo(query.into())
}

// Import ExtensionModel trait from models module
use crate::models::ExtensionModel;
