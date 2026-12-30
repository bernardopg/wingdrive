//! # Wire Bridge
//!
//! Lets a guest call operations of the Wire registry, the ones that the CLI and the apps use.
//! The registry trusts its callers with the whole library, and a guest must not get more
//! than its grant. So an operation is closed until [`scoped_payload`] has a rule for it.

use std::{path::PathBuf, sync::Arc, time::Duration};

use serde_json::Value;

use crate::{
	context::CoreContext, domain::addressing::WingPath, infra::api::ApiDispatcher,
	infra::wire::registry::LIBRARY_QUERIES, library::DeviceNames,
	ops::files::query::directory_listing::DirectoryListingInput,
};

use super::vdfs::{Vdfs, VdfsError};

/// Entries that one listing returns at most.
const MAX_LISTED: u32 = 1000;

/// How long a guest waits for an operation. Its thread and its job wait with it.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

/// Checks the input of an operation and ties it to the grant that covers it.
///
/// A new rule must check every path in the input, replace it with the resolved one, and
/// bound the size of the answer. The answer must not name anything outside the grant: a
/// `File` by id or path lists the other places of its content, for example.
fn scoped_payload(method: &str, payload: Value, vdfs: &Vdfs) -> Result<(Value, u64), VdfsError> {
	let invalid = |error: serde_json::Error| VdfsError::Invalid(error.to_string());
	match method {
		"query:files.directory_listing" => {
			let mut input: DirectoryListingInput =
				serde_json::from_value(payload).map_err(invalid)?;
			let folder = input.path.as_local_path().ok_or_else(|| {
				VdfsError::Denied("only folders of this device can be listed".into())
			})?;
			let (folder, grant_id) = vdfs.resolve(folder)?;
			input.path = WingPath::local(indexed_form(folder));
			input.limit = Some(
				input
					.limit
					.map_or(MAX_LISTED, |limit| limit.min(MAX_LISTED)),
			);
			Ok((serde_json::to_value(input).map_err(invalid)?, grant_id))
		}
		_ => Err(VdfsError::Denied(format!(
			"'{method}' is not open to extensions"
		))),
	}
}

/// Windows resolves a path to `\\?\C:\…`. The index stores it without that prefix.
fn indexed_form(path: PathBuf) -> PathBuf {
	match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
		Some(plain) if plain.as_bytes().get(1) == Some(&b':') => PathBuf::from(plain),
		_ => path,
	}
}

/// Runs an operation in the library of the invocation. Returns its answer as JSON, and the
/// grant it was read under.
pub(super) async fn call(
	core_context: Arc<CoreContext>,
	api_dispatcher: &ApiDispatcher,
	vdfs: &Vdfs,
	library_id: uuid::Uuid,
	method: &str,
	payload: &str,
) -> Result<(Vec<u8>, u64), VdfsError> {
	let mut payload =
		serde_json::from_str(payload).map_err(|error| VdfsError::Invalid(error.to_string()))?;
	DeviceNames::of_library(&core_context, Some(library_id))
		.await
		.map_err(|error| VdfsError::Failed(error.to_string()))?
		.receive(&mut payload)
		.map_err(|ambiguous| VdfsError::Invalid(ambiguous.to_string()))?;
	let (payload, grant_id) = scoped_payload(method, payload, vdfs)?;
	let handler = LIBRARY_QUERIES
		.get(method)
		.ok_or_else(|| VdfsError::Failed(format!("'{method}' is not registered")))?;
	let session = api_dispatcher
		.create_base_session()
		.map_err(VdfsError::Failed)?
		.with_library(library_id);
	let answer = tokio::time::timeout(OPERATION_TIMEOUT, handler(core_context, session, payload))
		.await
		.map_err(|_| VdfsError::Failed(format!("'{method}' took too long")))?
		.map_err(VdfsError::Failed)?;
	let answer =
		serde_json::to_vec(&answer).map_err(|error| VdfsError::Failed(error.to_string()))?;
	Ok((answer, grant_id))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::extension::grants::{Grantee, Grants, Root};
	use serde_json::json;
	use uuid::Uuid;

	#[test]
	fn verbatim_windows_paths_lose_their_prefix() {
		assert_eq!(
			indexed_form(PathBuf::from(r"\\?\C:\Users\sam")),
			PathBuf::from(r"C:\Users\sam")
		);
		// A network share has no form without the prefix that means the same.
		let share = PathBuf::from(r"\\?\UNC\nas\media");
		assert_eq!(indexed_form(share.clone()), share);
		assert_eq!(
			indexed_form(PathBuf::from("/home/sam")),
			PathBuf::from("/home/sam")
		);
	}

	#[test]
	fn an_operation_without_a_rule_is_closed_and_a_listing_is_bounded() {
		let folder = tempfile::tempdir().unwrap();
		let data = tempfile::tempdir().unwrap();
		let grantee = Grantee {
			extension_id: "photos".into(),
			library_id: Uuid::from_u128(1),
		};
		let grants = Arc::new(Grants::default());
		let root = folder.path().canonicalize().unwrap();
		grants.grant(
			grantee.clone(),
			vec![Root {
				given: folder.path().to_path_buf(),
				real: root.clone(),
			}],
		);
		let vdfs = Vdfs::new(grants, grantee, data.path());

		// Every operation that the registry offers, except the one with a rule.
		for method in LIBRARY_QUERIES
			.keys()
			.filter(|method| **method != "query:files.directory_listing")
		{
			let refused = scoped_payload(method, json!({}), &vdfs).unwrap_err();
			assert!(matches!(refused, VdfsError::Denied(_)), "{method}");
		}

		let listing = |path: WingPath, limit: Option<u32>| {
			scoped_payload(
				"query:files.directory_listing",
				json!({
					"path": path,
					"limit": limit,
					"include_hidden": null,
					"sort_by": "name",
					"folders_first": null,
				}),
				&vdfs,
			)
		};
		for (asked, given) in [(None, 1000), (Some(5), 5), (Some(u32::MAX), 1000)] {
			let (payload, _) = listing(WingPath::local(folder.path()), asked).unwrap();
			assert_eq!(payload["limit"], given);
		}
		assert!(matches!(
			listing(WingPath::local(data.path()), None),
			Err(VdfsError::Denied(_))
		));
		let elsewhere = WingPath::Physical {
			device_slug: "another-device".into(),
			path: root,
		};
		assert!(matches!(
			listing(elsewhere, None),
			Err(VdfsError::Denied(_))
		));
		assert!(matches!(
			scoped_payload("query:files.directory_listing", json!({}), &vdfs),
			Err(VdfsError::Invalid(_))
		));
	}
}
