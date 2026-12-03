//! Verifies duplicate detection against ordinary files and overlapping selections.

use std::{collections::HashSet, sync::Arc, time::Duration};

use serde_json::json;
use tempfile::TempDir;
use wing_core::{
	domain::addressing::WingPath,
	infra::{daemon::rpc::RpcServer, event::Event, job::output::JobOutput},
	Core,
};

#[tokio::test]
async fn overlapping_roots_do_not_list_the_same_file_as_two_copies(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let root = TempDir::new()?;
	let core = Arc::new(Core::new(root.path().join("daemon")).await?);
	let library = core.libraries.list().await.remove(0);
	let scanned = root.path().join("scan");
	let nested = scanned.join("nested");
	tokio::fs::create_dir_all(&nested).await?;
	let first = nested.join("copy.txt");
	let second = scanned.join("copy.txt");
	let different = scanned.join("different.txt");
	let contents = vec![b'a'; 2048];
	tokio::fs::write(&first, &contents).await?;
	tokio::fs::write(&second, &contents).await?;
	tokio::fs::write(&different, vec![b'b'; contents.len()]).await?;
	#[cfg(unix)]
	tokio::fs::symlink(&first, scanned.join("shortcut.txt")).await?;
	let paths = [scanned, nested.clone(), first.clone(), nested.join("..")];
	let scan = |input| {
		RpcServer::execute_json_operation(
			"action:files.duplicate_detection.input",
			Some(library.id()),
			input,
			&core,
		)
	};
	let error = scan(json!({ "paths": [], "algorithm": "content_hash", "threshold": 1.0 }))
		.await
		.unwrap_err();
	assert!(error.contains("At least one path"), "{error}");

	for (mode, expected) in [
		("content_hash", vec![first.clone(), second.clone()]),
		("deep_scan", vec![first.clone(), second.clone()]),
		("name_and_size", vec![first.clone(), second.clone()]),
		(
			"size_only",
			vec![first.clone(), second.clone(), different.clone()],
		),
	] {
		let mut events = core.events.subscribe();
		let receipt = scan(json!({ "paths": paths, "algorithm": mode, "threshold": 1.0 })).await?;
		let id = receipt["id"].as_str().unwrap();
		let completed = async {
			loop {
				match events.recv().await? {
					Event::JobCompleted { job_id, output, .. } if job_id == id => {
						return Ok(output)
					}
					Event::JobFailed { job_id, error, .. } if job_id == id => {
						anyhow::bail!("duplicate scan failed: {error}");
					}
					_ => {}
				}
			}
		};
		let JobOutput::DuplicateDetection {
			groups,
			total_duplicates,
			potential_savings,
			..
		} = tokio::time::timeout(Duration::from_secs(20), completed).await??
		else {
			panic!("unexpected job output");
		};

		assert_eq!(groups.len(), 1);
		let extra_copies = expected.len() - 1;
		assert_eq!(
			total_duplicates, extra_copies,
			"overlapping roots overcounted copies"
		);
		assert_eq!(potential_savings, (extra_copies * contents.len()) as u64);
		assert_eq!(groups[0].paths.len(), expected.len());
		let returned: HashSet<_> = groups[0]
			.paths
			.iter()
			.filter_map(WingPath::as_local_path)
			.collect();
		assert_eq!(
			returned,
			expected
				.iter()
				.map(std::path::PathBuf::as_path)
				.collect::<HashSet<_>>()
		);
	}

	core.shutdown().await?;
	Ok(())
}
