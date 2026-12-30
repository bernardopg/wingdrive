//! Integration tests for search functionality
//!
//! This test suite verifies search operations across both persistent (indexed)
//! and ephemeral (in-memory) indexes, ensuring correct routing and results.
//!
//! Tests cover:
//! - Persistent search (FTS5 database with full metadata)
//! - Ephemeral search (in-memory NameRegistry with limited metadata)
//! - Filter application (file types, size, date, content types)
//! - Index type detection and routing
//! - Result accuracy and relevance scoring

mod helpers;

use helpers::*;
use std::path::PathBuf;
use tokio::time::Duration;
use uuid::Uuid;
use wing_core::{
	domain::{addressing::WingPath, ContentKind},
	infra::{api::SessionContext, query::LibraryQuery},
	location::IndexMode,
	ops::{
		indexing::{IndexScope, IndexerJob, IndexerJobConfig},
		search::{
			input::{
				DateField, DateRangeFilter, FileSearchInput, PaginationOptions, SearchFilters,
				SearchMode, SearchScope, SizeRangeFilter, SortDirection, SortField, SortOptions,
				TagFilter,
			},
			query::FileSearchQuery,
			IndexType,
		},
	},
};

// Helper function to execute search queries
async fn execute_search(
	harness: &IndexingHarness,
	input: FileSearchInput,
) -> anyhow::Result<wing_core::ops::search::output::FileSearchOutput> {
	let query = FileSearchQuery::new(input);
	let device_id = wing_core::device::get_current_device_id();
	let device_name = wing_core::device::get_current_device_slug();
	let mut session = SessionContext::device_session(device_id, device_name);
	session.current_library_id = Some(harness.library.id());

	let result = query.execute(harness.core.context.clone(), session).await?;
	Ok(result)
}

// Helper function to index a directory in ephemeral mode
async fn index_ephemeral(
	harness: &IndexingHarness,
	path: PathBuf,
	scope: IndexScope,
) -> anyhow::Result<()> {
	let wing_path = WingPath::local(path.clone());
	let global_index = harness.core.context.ephemeral_cache().get_global_index();

	let indexer_config = IndexerJobConfig::ephemeral_browse(wing_path, scope, false);
	let mut indexer_job = IndexerJob::new(indexer_config);
	indexer_job.set_ephemeral_index(global_index);

	let index_handle = harness.library.jobs().dispatch(indexer_job).await?;
	index_handle.wait().await?;

	harness
		.core
		.context
		.ephemeral_cache()
		.mark_indexing_complete(&path, scope);

	Ok(())
}

// ============================================================================
// PERSISTENT SEARCH TESTS (Indexed Locations)
// ============================================================================

#[tokio::test]
async fn test_persistent_search_basic() -> anyhow::Result<()> {
	// Tests basic search in a persistent indexed location
	let harness = IndexingHarnessBuilder::new("persistent_search_basic")
		.disable_watcher()
		.build()
		.await?;

	let test_location = harness.create_test_location("test_search").await?;

	// Create diverse file structure
	test_location.create_dir("documents").await?;
	test_location.create_dir("images").await?;
	test_location.create_dir("code").await?;

	test_location
		.write_file("documents/report.txt", "Annual report content")
		.await?;
	test_location
		.write_file("documents/notes.md", "Meeting notes")
		.await?;
	test_location
		.write_file("images/photo.jpg", "fake jpg data")
		.await?;
	test_location
		.write_file("images/screenshot.png", "fake png data")
		.await?;
	test_location
		.write_file("code/main.rs", "fn main() {}")
		.await?;
	test_location
		.write_file("code/lib.rs", "pub fn test() {}")
		.await?;

	// Index the location
	let location = test_location
		.index("Test Location", IndexMode::Shallow)
		.await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search for "report"
	let search_input = FileSearchInput {
		query: "report".to_string(),
		scope: SearchScope::Location {
			location_id: location.uuid,
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let results = execute_search(&harness, search_input).await?;

	// Verify it used persistent index
	assert_eq!(
		results.index_type,
		IndexType::Persistent,
		"Should use persistent index for indexed location"
	);

	// Verify results
	assert!(!results.results.is_empty(), "Should find report.txt");
	let found_report = results.results.iter().any(|r| r.file.name == "report");
	assert!(found_report, "Should find report.txt by name");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_persistent_search_with_filters() -> anyhow::Result<()> {
	// Tests search with various filters in persistent index
	let harness = IndexingHarnessBuilder::new("persistent_search_filters")
		.disable_watcher()
		.build()
		.await?;

	let test_location = harness.create_test_location("test_search").await?;

	// Create files with different types and sizes
	test_location.create_dir("mixed").await?;

	// Small text files
	test_location
		.write_file("mixed/small.txt", "Small content")
		.await?;
	test_location
		.write_file("mixed/readme.md", "# Readme")
		.await?;

	// Larger files (simulate with repeated content)
	let large_content = "x".repeat(10000);
	test_location
		.write_file("mixed/large.txt", &large_content)
		.await?;

	// Different file types
	test_location
		.write_file("mixed/script.rs", "fn main() {}")
		.await?;
	test_location
		.write_file("mixed/data.json", r#"{"key": "value"}"#)
		.await?;

	// Content mode: the content-type filter reads the content identity,
	// which shallow indexing does not create.
	let location = test_location
		.index("Test Location", IndexMode::Content)
		.await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Test 1: Filter by file type (text files)
	let text_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Location {
			location_id: location.uuid,
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			file_types: Some(vec!["txt".to_string()]),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Name,
			direction: SortDirection::Asc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let text_results = execute_search(&harness, text_search).await?;
	assert_eq!(text_results.index_type, IndexType::Persistent);

	let txt_count = text_results
		.results
		.iter()
		.filter(|r| r.file.extension.as_deref() == Some("txt"))
		.count();
	assert!(txt_count >= 2, "Should find at least 2 .txt files");

	// Test 2: Filter by size range (files > 5000 bytes)
	let size_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Location {
			location_id: location.uuid,
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			size_range: Some(SizeRangeFilter {
				min: Some(5000),
				max: None,
			}),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Size,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let size_results = execute_search(&harness, size_search).await?;
	assert_eq!(size_results.index_type, IndexType::Persistent);

	let large_files = size_results
		.results
		.iter()
		.filter(|r| r.file.size >= 5000)
		.count();
	assert!(large_files >= 1, "Should find at least 1 large file");

	// Test 3: Filter by content type (Code)
	let code_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Location {
			location_id: location.uuid,
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			content_types: Some(vec![ContentKind::Code]),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Name,
			direction: SortDirection::Asc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let code_results = execute_search(&harness, code_search).await?;
	assert_eq!(code_results.index_type, IndexType::Persistent);

	// Should find .rs files (Code content type)
	let has_rust = code_results
		.results
		.iter()
		.any(|r| r.file.extension.as_deref() == Some("rs"));
	assert!(has_rust, "Should find Rust files with Code content type");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_persistent_search_by_path() -> anyhow::Result<()> {
	// Tests search scoped to a specific directory path
	let harness = IndexingHarnessBuilder::new("persistent_search_path")
		.disable_watcher()
		.build()
		.await?;

	let test_location = harness.create_test_location("test_search").await?;

	// Create nested structure
	test_location.create_dir("folder_a").await?;
	test_location.create_dir("folder_b").await?;

	test_location
		.write_file("folder_a/test.txt", "Content A")
		.await?;
	test_location
		.write_file("folder_b/test.txt", "Content B")
		.await?;
	test_location.write_file("root.txt", "Root content").await?;

	test_location
		.index("Test Location", IndexMode::Shallow)
		.await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search within folder_a only
	let folder_a_path = test_location.path().join("folder_a");
	let device_slug = wing_core::device::get_current_device_slug();
	let folder_a_path = WingPath::Physical {
		device_slug,
		path: folder_a_path.to_path_buf(),
	};

	let path_search = FileSearchInput {
		query: "test".to_string(),
		scope: SearchScope::Path {
			path: folder_a_path,
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let results = execute_search(&harness, path_search).await?;
	assert_eq!(results.index_type, IndexType::Persistent);

	// Should only find test.txt from folder_a, not folder_b
	assert_eq!(
		results.results.len(),
		1,
		"Should only find file in folder_a"
	);
	assert!(results.results[0].file.name == "test");

	harness.shutdown().await?;
	Ok(())
}

// ============================================================================
// EPHEMERAL SEARCH TESTS (Non-Indexed Directories)
// ============================================================================

#[tokio::test]
async fn test_ephemeral_search_basic() -> anyhow::Result<()> {
	// Tests basic search in ephemeral (non-indexed) directory
	let harness = IndexingHarnessBuilder::new("ephemeral_search_basic")
		.disable_watcher()
		.build()
		.await?;

	let test_root = harness.temp_path();
	let search_dir = test_root.join("ephemeral_files");

	tokio::fs::create_dir_all(&search_dir).await?;
	tokio::fs::write(search_dir.join("document.txt"), "Important document").await?;
	tokio::fs::write(search_dir.join("notes.md"), "Meeting notes").await?;
	tokio::fs::write(search_dir.join("code.rs"), "fn main() {}").await?;

	// Index in ephemeral mode
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Debug: Check if files exist in ephemeral cache
	if let Some(index_arc) = harness
		.core
		.context
		.ephemeral_cache()
		.get_for_path(&search_dir)
	{
		let index = index_arc.read().await;
		let all_paths = index.list_directory(&search_dir).unwrap_or_default();
		eprintln!(
			"Ephemeral cache has {} entries for {:?}",
			all_paths.len(),
			search_dir
		);
		for path in all_paths.iter().take(10) {
			eprintln!("  - {:?}", path);
		}
	} else {
		eprintln!("No ephemeral cache found for {:?}", search_dir);
	}

	// Search for "document"
	let search_input = FileSearchInput {
		query: "document".to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let results = execute_search(&harness, search_input).await?;

	// Debug output
	eprintln!(
		"Search results: {} found, index type: {:?}",
		results.total_found, results.index_type
	);
	eprintln!("Results count: {}", results.results.len());
	for (i, result) in results.results.iter().enumerate() {
		eprintln!(
			"  Result {}: {} (score: {})",
			i, result.file.name, result.score
		);
	}

	// Verify it used ephemeral index
	assert_eq!(
		results.index_type,
		IndexType::Ephemeral,
		"Should use ephemeral index for non-indexed directory"
	);

	// Verify results
	assert!(!results.results.is_empty(), "Should find document.txt");
	let found_document = results.results.iter().any(|r| r.file.name == "document");
	assert!(found_document, "Should find document.txt by name");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_ephemeral_search_with_filters() -> anyhow::Result<()> {
	// Tests ephemeral search with file type and size filters
	let harness = IndexingHarnessBuilder::new("ephemeral_search_filters")
		.disable_watcher()
		.build()
		.await?;

	let test_root = harness.temp_path();
	let search_dir = test_root.join("ephemeral_mixed");

	tokio::fs::create_dir_all(&search_dir).await?;

	// Create files with different types
	tokio::fs::write(search_dir.join("file1.txt"), "Small text").await?;
	tokio::fs::write(search_dir.join("file2.md"), "# Markdown").await?;
	tokio::fs::write(search_dir.join("script.rs"), "fn main() {}").await?;
	tokio::fs::write(search_dir.join("data.json"), r#"{"key": "value"}"#).await?;

	// Large file
	let large_content = "x".repeat(10000);
	tokio::fs::write(search_dir.join("large.txt"), &large_content).await?;

	// Ephemeral index
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Test 1: Filter by file type (.txt files)
	let txt_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			file_types: Some(vec!["txt".to_string()]),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Name,
			direction: SortDirection::Asc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let txt_results = execute_search(&harness, txt_search).await?;
	assert_eq!(txt_results.index_type, IndexType::Ephemeral);

	let txt_count = txt_results
		.results
		.iter()
		.filter(|r| r.file.extension.as_deref() == Some("txt"))
		.count();
	assert_eq!(txt_count, 2, "Should find 2 .txt files");

	// Test 2: Filter by size range
	let size_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			size_range: Some(SizeRangeFilter {
				min: Some(5000),
				max: None,
			}),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Size,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let size_results = execute_search(&harness, size_search).await?;
	assert_eq!(size_results.index_type, IndexType::Ephemeral);
	assert!(
		!size_results.results.is_empty(),
		"Should find at least 1 large file"
	);

	// Test 3: Filter by content type (Code)
	let code_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			content_types: Some(vec![ContentKind::Code]),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Name,
			direction: SortDirection::Asc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let code_results = execute_search(&harness, code_search).await?;
	assert_eq!(code_results.index_type, IndexType::Ephemeral);

	// Should find .rs files (identified as Code by FileTypeRegistry)
	let has_rust = code_results
		.results
		.iter()
		.any(|r| r.file.extension.as_deref() == Some("rs"));
	assert!(has_rust, "Should find Rust files via content type filter");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_ephemeral_search_date_filter() -> anyhow::Result<()> {
	// Tests ephemeral search with date range filtering
	let harness = IndexingHarnessBuilder::new("ephemeral_search_dates")
		.disable_watcher()
		.build()
		.await?;

	let test_root = harness.temp_path();
	let search_dir = test_root.join("ephemeral_dated");

	tokio::fs::create_dir_all(&search_dir).await?;

	// Create some files (they'll all have recent timestamps)
	tokio::fs::write(search_dir.join("recent1.txt"), "Content 1").await?;
	tokio::fs::write(search_dir.join("recent2.txt"), "Content 2").await?;

	// Ephemeral index
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search with date filter (files from last hour)
	let one_hour_ago = wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(1);

	let date_search = FileSearchInput {
		query: String::new(), // Empty query lists the whole scope, so only the filters narrow it
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Fast,
		filters: SearchFilters {
			date_range: Some(DateRangeFilter {
				field: DateField::ModifiedAt,
				start: Some(one_hour_ago),
				end: None,
			}),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::ModifiedAt,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let results = execute_search(&harness, date_search).await?;
	assert_eq!(results.index_type, IndexType::Ephemeral);
	assert!(
		results.results.len() >= 2,
		"Should find recently created files"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_ephemeral_search_substring_matching() -> anyhow::Result<()> {
	// Tests ephemeral search substring and prefix matching
	let harness = IndexingHarnessBuilder::new("ephemeral_search_substring")
		.disable_watcher()
		.build()
		.await?;

	let test_root = harness.temp_path();
	let search_dir = test_root.join("ephemeral_names");

	tokio::fs::create_dir_all(&search_dir).await?;

	// Create files with similar names
	tokio::fs::write(search_dir.join("test_file.txt"), "Content").await?;
	tokio::fs::write(search_dir.join("file_test.txt"), "Content").await?;
	tokio::fs::write(search_dir.join("testcase.txt"), "Content").await?;
	tokio::fs::write(search_dir.join("my_test_data.txt"), "Content").await?;

	// Ephemeral index
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search for "test" (should match all files with "test" in name)
	let search_input = FileSearchInput {
		query: "test".to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let results = execute_search(&harness, search_input).await?;
	assert_eq!(results.index_type, IndexType::Ephemeral);
	assert_eq!(
		results.results.len(),
		4,
		"Should find all 4 files with 'test' in name"
	);

	// Verify prefix matches score higher than substring matches
	let first_result = &results.results[0];
	assert!(
		first_result.file.name.starts_with("test"),
		"Prefix match should score highest"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_mid_word_query_matches_in_indexed_and_unindexed_folders() -> anyhow::Result<()> {
	// SEARCH-004: FTS5 matches word prefixes, so `ar` found nothing once a
	// folder was indexed, while the ephemeral search of the same folder found
	// every name containing it.
	let harness = IndexingHarnessBuilder::new("mid_word_search")
		.disable_watcher()
		.build()
		.await?;
	let names = [
		"harbor-lights.jpg",
		"night-market.jpg",
		"wallpaper-dark.png",
		"sunset.jpg",
	];
	let input = |path: WingPath| FileSearchInput {
		query: "ar".to_string(),
		scope: SearchScope::Path { path },
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};
	let found = |output: &wing_core::ops::search::output::FileSearchOutput| {
		let mut names: Vec<String> = output.results.iter().map(|r| r.file.name.clone()).collect();
		names.sort();
		names
	};
	let expected = vec![
		"harbor-lights".to_string(),
		"night-market".to_string(),
		"wallpaper-dark".to_string(),
	];

	let unindexed = harness.temp_path().join("unindexed_photos");
	tokio::fs::create_dir_all(&unindexed).await?;
	for name in names {
		tokio::fs::write(unindexed.join(name), "x").await?;
	}
	index_ephemeral(&harness, unindexed.clone(), IndexScope::Recursive).await?;
	let ephemeral = execute_search(&harness, input(WingPath::local(unindexed))).await?;
	assert_eq!(ephemeral.index_type, IndexType::Ephemeral);

	let location = harness.create_test_location("indexed_photos").await?;
	for name in names {
		location.write_file(name, "x").await?;
	}
	location.index("Photos", IndexMode::Shallow).await?;
	tokio::time::sleep(Duration::from_millis(500)).await;
	let device_slug = wing_core::device::get_current_device_slug();
	let persistent = execute_search(
		&harness,
		input(WingPath::Physical {
			device_slug,
			path: location.path().to_path_buf(),
		}),
	)
	.await?;
	assert_eq!(persistent.index_type, IndexType::Persistent);

	let ephemeral_names: Vec<String> = found(&ephemeral)
		.into_iter()
		.map(|n| n.split('.').next().unwrap_or_default().to_string())
		.collect();
	assert_eq!(ephemeral_names, expected, "unindexed folder");
	assert_eq!(found(&persistent), expected, "indexed folder");

	harness.shutdown().await?;
	Ok(())
}

// ============================================================================
// INDEX ROUTING TESTS
// ============================================================================

#[tokio::test]
async fn test_search_routing_indexed_vs_ephemeral() -> anyhow::Result<()> {
	// Tests that search correctly routes between persistent and ephemeral indexes
	let harness = IndexingHarnessBuilder::new("search_routing")
		.disable_watcher()
		.build()
		.await?;

	// Create an indexed location
	let indexed_location = harness.create_test_location("indexed").await?;
	indexed_location
		.write_file("indexed_file.txt", "Content")
		.await?;
	let location = indexed_location
		.index("Indexed Location", IndexMode::Shallow)
		.await?;

	// Create an ephemeral directory
	let test_root = harness.temp_path();
	let ephemeral_dir = test_root.join("ephemeral");
	tokio::fs::create_dir_all(&ephemeral_dir).await?;
	tokio::fs::write(ephemeral_dir.join("ephemeral_file.txt"), "Content").await?;

	// Index ephemeral directory
	index_ephemeral(&harness, ephemeral_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search in indexed location - should use Persistent
	let indexed_search = FileSearchInput {
		query: "indexed".to_string(),
		scope: SearchScope::Location {
			location_id: location.uuid,
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let indexed_results = execute_search(&harness, indexed_search).await?;
	assert_eq!(
		indexed_results.index_type,
		IndexType::Persistent,
		"Indexed location should use Persistent index"
	);

	// Search in ephemeral directory - should use Ephemeral
	let ephemeral_search = FileSearchInput {
		query: "ephemeral".to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(ephemeral_dir.clone()),
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};

	let ephemeral_results = execute_search(&harness, ephemeral_search).await?;
	assert_eq!(
		ephemeral_results.index_type,
		IndexType::Ephemeral,
		"Ephemeral directory should use Ephemeral index"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_ephemeral_search_result_limit() -> anyhow::Result<()> {
	// Tests that ephemeral search respects the 200 result limit
	let harness = IndexingHarnessBuilder::new("ephemeral_search_limit")
		.disable_watcher()
		.build()
		.await?;

	let test_root = harness.temp_path();
	let search_dir = test_root.join("many_files");

	tokio::fs::create_dir_all(&search_dir).await?;

	// Create 250 files (exceeds ephemeral limit of 200)
	for i in 0..250 {
		tokio::fs::write(search_dir.join(format!("file_{:03}.txt", i)), "Content").await?;
	}

	// Ephemeral index
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;

	tokio::time::sleep(Duration::from_millis(500)).await;

	// Search for "file" (should match all 250 files)
	let search_input = FileSearchInput {
		query: "file".to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(search_dir.clone()),
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: 300, // Request more than ephemeral limit
			offset: 0,
		},
	};

	let results = execute_search(&harness, search_input).await?;
	assert_eq!(results.index_type, IndexType::Ephemeral);

	// Should be capped at 200 (ephemeral limit)
	assert!(
		results.results.len() <= 200,
		"Ephemeral search should cap at 200 results, got {}",
		results.results.len()
	);

	harness.shutdown().await?;
	Ok(())
}

// ============================================================================
// REFINEMENT BAR: FACETS OVER THE WHOLE MATCH SET AND HIDDEN FILES
// ============================================================================

async fn write_refinement_files(dir: &std::path::Path) -> anyhow::Result<()> {
	tokio::fs::create_dir_all(dir).await?;
	// "plan" is a separate FTS token in every name, and no name starts with it,
	// so ephemeral search falls through to substring matching.
	tokio::fs::write(dir.join("q3 plan.txt"), "small").await?;
	tokio::fs::write(dir.join("big plan.txt"), "x".repeat(10_000)).await?;
	tokio::fs::write(dir.join("x plan.rs"), "fn main() {}").await?;
	tokio::fs::write(dir.join(".hidden plan.txt"), "secret").await?;
	Ok(())
}

fn refinement_input(scope: SearchScope, filters: SearchFilters) -> FileSearchInput {
	FileSearchInput {
		query: "plan".to_string(),
		scope,
		mode: SearchMode::Normal,
		filters,
		sort: SortOptions {
			field: SortField::Relevance,
			direction: SortDirection::Desc,
		},
		// One row per page: totals and facets must still cover every match.
		pagination: PaginationOptions {
			limit: 1,
			offset: 0,
		},
	}
}

fn visible_only() -> SearchFilters {
	SearchFilters {
		include_hidden: Some(false),
		..Default::default()
	}
}

/// Checks a search over the four refinement files with hidden files excluded.
fn assert_refinement_facets(output: &wing_core::ops::search::output::FileSearchOutput) {
	assert_eq!(output.total_found, 3, "hidden file must be excluded");
	assert_eq!(output.results.len(), 1, "only one row per page");
	assert_eq!(output.facets.file_types.get("txt"), Some(&2));
	assert_eq!(output.facets.file_types.get("rs"), Some(&1));
	assert_eq!(output.facets.size_ranges.get("1 KB - 1 MB"), Some(&1));
	assert_eq!(output.facets.size_ranges.values().sum::<u64>(), 3);
	assert_eq!(output.facets.kinds.values().sum::<u64>(), 3);
	assert!(output.results.iter().all(|r| !r.file.name.starts_with('.')));
}

#[tokio::test]
async fn test_ephemeral_search_facets_and_hidden_filter() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("ephemeral_search_facets")
		.disable_watcher()
		.build()
		.await?;

	let search_dir = harness.temp_path().join("refine");
	write_refinement_files(&search_dir).await?;
	index_ephemeral(&harness, search_dir.clone(), IndexScope::Recursive).await?;
	let scope = || SearchScope::Path {
		path: WingPath::local(search_dir.clone()),
	};

	let visible = execute_search(&harness, refinement_input(scope(), visible_only())).await?;
	assert_eq!(visible.index_type, IndexType::Ephemeral);
	assert_refinement_facets(&visible);
	assert_eq!(visible.facets.kinds.get("code"), Some(&1));

	let all = execute_search(
		&harness,
		refinement_input(
			scope(),
			SearchFilters {
				include_hidden: Some(true),
				..Default::default()
			},
		),
	)
	.await?;
	assert_eq!(all.total_found, 4, "hidden pill on includes dot files");

	let txt = execute_search(
		&harness,
		refinement_input(
			scope(),
			SearchFilters {
				file_types: Some(vec!["txt".to_string()]),
				..visible_only()
			},
		),
	)
	.await?;
	assert_eq!(txt.total_found, 2);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_persistent_search_facets_and_hidden_filter() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("persistent_search_facets")
		.disable_watcher()
		.build()
		.await?;

	let test_location = harness.create_test_location("refine").await?;
	write_refinement_files(test_location.path()).await?;
	let location = test_location
		.index("Refine Location", IndexMode::Shallow)
		.await?;
	tokio::time::sleep(Duration::from_millis(500)).await;
	let scope = || SearchScope::Location {
		location_id: location.uuid,
	};

	let visible = execute_search(&harness, refinement_input(scope(), visible_only())).await?;
	assert_eq!(visible.index_type, IndexType::Persistent);
	assert_refinement_facets(&visible);

	let all = execute_search(
		&harness,
		refinement_input(
			scope(),
			SearchFilters {
				include_hidden: Some(true),
				..Default::default()
			},
		),
	)
	.await?;
	assert_eq!(all.total_found, 4, "hidden pill on includes dot files");

	let large = execute_search(
		&harness,
		refinement_input(
			scope(),
			SearchFilters {
				size_range: Some(SizeRangeFilter {
					min: Some(1024),
					max: None,
				}),
				..visible_only()
			},
		),
	)
	.await?;
	assert_eq!(large.total_found, 1);

	harness.shutdown().await?;
	Ok(())
}

async fn write_case_files(dir: &std::path::Path) -> anyhow::Result<()> {
	tokio::fs::create_dir_all(dir).await?;
	tokio::fs::write(dir.join("camera plan.JPG"), "upper").await?;
	tokio::fs::write(dir.join("phone plan.jpg"), "lower").await?;
	Ok(())
}

fn case_input(scope: SearchScope, extension: &str) -> FileSearchInput {
	let mut input = refinement_input(
		scope,
		SearchFilters {
			file_types: Some(vec![extension.to_string()]),
			..visible_only()
		},
	);
	input.pagination.limit = 10;
	input
}

fn local_path(path: &WingPath) -> PathBuf {
	match path {
		WingPath::Physical { path, .. } => path.clone(),
		other => panic!("expected a physical path, got {other:?}"),
	}
}

/// Every result points at a file that exists, so a lowercased extension never
/// becomes part of the path on a case-sensitive file system.
fn assert_case_results(output: &wing_core::ops::search::output::FileSearchOutput) {
	assert_eq!(output.total_found, 2);
	assert_eq!(output.facets.file_types.get("jpg"), Some(&2));
	assert_eq!(
		output.facets.file_types.len(),
		1,
		"extension facets ignore case"
	);
	for result in &output.results {
		let path = local_path(&result.file.wing_path);
		assert!(
			path.exists(),
			"result path {} does not exist",
			path.display()
		);
	}
}

#[tokio::test]
async fn test_uppercase_extensions_keep_their_real_path() -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use wing_core::{infra::db::entities::entry, ops::indexing::PathResolver};

	let harness = IndexingHarnessBuilder::new("uppercase_extension_paths")
		.disable_watcher()
		.build()
		.await?;

	// Indexed location: stored rows, PathResolver and search.
	let test_location = harness.create_test_location("case").await?;
	write_case_files(test_location.path()).await?;
	let location = test_location
		.index("Case Location", IndexMode::Shallow)
		.await?;
	tokio::time::sleep(Duration::from_millis(500)).await;
	let db = harness.library.db().conn();

	let camera = entry::Entity::find()
		.filter(entry::Column::Name.eq("camera plan"))
		.one(db)
		.await?
		.expect("camera plan.JPG is indexed");
	assert_eq!(camera.extension.as_deref(), Some("JPG"));
	assert_eq!(
		PathResolver::get_full_path(db, camera.id).await?,
		test_location.path().join("camera plan.JPG")
	);

	let location_scope = || SearchScope::Location {
		location_id: location.uuid,
	};
	for extension in ["jpg", "JPG"] {
		let output = execute_search(&harness, case_input(location_scope(), extension)).await?;
		assert_eq!(output.index_type, IndexType::Persistent);
		assert_case_results(&output);
	}

	// Rows written before extensions kept their case hold lowercase. A rescan
	// sees the rebuilt path missing and the same inode, and rewrites the row.
	entry::Entity::update_many()
		.col_expr(
			entry::Column::Extension,
			sea_orm::sea_query::Expr::value("jpg"),
		)
		.filter(entry::Column::Id.eq(camera.id))
		.exec(db)
		.await?;
	location.reindex().await?;
	let repaired = entry::Entity::find_by_id(camera.id)
		.one(db)
		.await?
		.expect("the rescan keeps the entry's id");
	assert_eq!(repaired.extension.as_deref(), Some("JPG"));

	// Unindexed folder: listing names and the extension filter.
	let browse_dir = harness.temp_path().join("browse-case");
	write_case_files(&browse_dir).await?;
	index_ephemeral(&harness, browse_dir.clone(), IndexScope::Recursive).await?;
	let browse_scope = || SearchScope::Path {
		path: WingPath::local(browse_dir.clone()),
	};
	for extension in ["jpg", "JPG"] {
		let output = execute_search(&harness, case_input(browse_scope(), extension)).await?;
		assert_eq!(output.index_type, IndexType::Ephemeral);
		assert_case_results(&output);
		assert!(output
			.results
			.iter()
			.any(|result| result.file.extension.as_deref() == Some("JPG")));
	}

	harness.shutdown().await?;
	Ok(())
}

async fn rpc(
	harness: &IndexingHarness,
	method: &str,
	payload: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
	wing_core::infra::daemon::rpc::RpcServer::execute_json_operation(
		method,
		Some(harness.library.id()),
		payload,
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)
}

fn tag_search(query: &str, include: Vec<uuid::Uuid>, exclude: Vec<uuid::Uuid>) -> FileSearchInput {
	FileSearchInput {
		query: query.to_string(),
		scope: SearchScope::Library,
		mode: if query.is_empty() {
			SearchMode::Fast
		} else {
			SearchMode::Normal
		},
		filters: SearchFilters {
			tags: Some(wing_core::ops::search::input::TagFilter { include, exclude }),
			..Default::default()
		},
		sort: SortOptions::default(),
		pagination: PaginationOptions::default(),
	}
}

fn names_of(output: &wing_core::ops::search::output::FileSearchOutput) -> Vec<String> {
	let mut names: Vec<String> = output.results.iter().map(|r| r.file.name.clone()).collect();
	names.sort();
	names
}

#[tokio::test]
async fn test_tag_filters_include_all_and_exclude_any_tag() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("search_tag_filters")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("tagged").await?;
	location
		.write_file("report final.txt", "final words")
		.await?;
	location
		.write_file("report draft.txt", "draft words")
		.await?;
	location
		.write_file("report copy.txt", "draft words")
		.await?;
	location.write_file("notes.txt", "notes").await?;
	location.index("Tagged", IndexMode::Content).await?;

	let entry = |name: &'static str| {
		let db = harness.library.db().conn().clone();
		async move {
			use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
			let entry = wing_core::infra::db::entities::entry::Entity::find()
				.filter(wing_core::infra::db::entities::entry::Column::Name.eq(name))
				.one(&db)
				.await?
				.ok_or_else(|| anyhow::anyhow!("{name} is not indexed"))?;
			let content = wing_core::infra::db::entities::content_identity::Entity::find_by_id(
				entry.content_id.expect("content indexing identifies files"),
			)
			.one(&db)
			.await?
			.expect("content identity row");
			anyhow::Ok((entry.uuid.unwrap(), content.uuid.unwrap()))
		}
	};
	let (final_entry, _) = entry("report final").await?;
	let (_, draft_content) = entry("report draft").await?;
	let create = |name: &str, apply_to: serde_json::Value| {
		rpc(
			&harness,
			"action:tags.create.input",
			serde_json::json!({ "canonical_name": name, "aliases": [], "apply_to": apply_to }),
		)
	};
	let keep: uuid::Uuid = serde_json::from_value(
		create(
			"keep",
			serde_json::json!({ "type": "EntryUuid", "ids": [final_entry] }),
		)
		.await?["tag_id"]
			.clone(),
	)?;
	// Tagging the content tags both files that share it.
	let draft: uuid::Uuid = serde_json::from_value(
		create(
			"draft",
			serde_json::json!({ "type": "Content", "ids": [draft_content] }),
		)
		.await?["tag_id"]
			.clone(),
	)?;
	let unused = uuid::Uuid::new_v4();

	for query in ["report", ""] {
		let only_keep = execute_search(&harness, tag_search(query, vec![keep], vec![])).await?;
		assert_eq!(names_of(&only_keep), ["report final"], "query {query:?}");
		let drafts = execute_search(&harness, tag_search(query, vec![draft], vec![])).await?;
		assert_eq!(
			names_of(&drafts),
			["report copy", "report draft"],
			"query {query:?}"
		);
		let not_draft = execute_search(&harness, tag_search(query, vec![], vec![draft])).await?;
		let names = names_of(&not_draft);
		assert!(names.contains(&"report final".to_string()), "{names:?}");
		assert!(
			!names
				.iter()
				.any(|name| name == "report draft" || name == "report copy"),
			"query {query:?}: {names:?}"
		);
		let both = execute_search(&harness, tag_search(query, vec![keep, draft], vec![])).await?;
		assert!(both.results.is_empty(), "every included tag is required");
		let unknown = execute_search(&harness, tag_search(query, vec![unused], vec![])).await?;
		assert!(unknown.results.is_empty());
		let excluded_all =
			execute_search(&harness, tag_search(query, vec![keep], vec![keep])).await?;
		assert!(excluded_all.results.is_empty());
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_invalid_search_input_is_refused() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("search_invalid_input")
		.disable_watcher()
		.build()
		.await?;
	let base = || tag_search("report", vec![], vec![]);
	let mut cases = Vec::new();
	let mut input = base();
	input.query = "   ".to_string();
	cases.push((input, "Query cannot be empty"));
	let mut input = base();
	input.query = "x".repeat(1001);
	cases.push((input, "cannot exceed 1000 characters"));
	let mut input = base();
	input.pagination.limit = 0;
	cases.push((input, "greater than 0"));
	let mut input = base();
	input.pagination.limit = 1001;
	cases.push((input, "cannot exceed 1000"));
	let mut input = base();
	input.filters.date_range = Some(DateRangeFilter {
		field: DateField::ModifiedAt,
		start: Some(wing_core::timestamp::Timestamp::now()),
		end: Some(wing_core::timestamp::Timestamp::now() - ::time::Duration::days(1)),
	});
	cases.push((input, "start must be before end"));
	let mut input = base();
	input.filters.size_range = Some(SizeRangeFilter {
		min: Some(10),
		max: Some(1),
	});
	cases.push((input, "min must be less than max"));
	for (input, message) in cases {
		let error = execute_search(&harness, input)
			.await
			.unwrap_err()
			.to_string();
		assert!(error.contains(message), "expected {message:?}, got {error}");
	}

	harness.shutdown().await?;
	Ok(())
}

/// A location whose folder name is a prefix of another location's folder name
/// (`docs` and `docs-archive`) must not decide how the other one is searched.
#[tokio::test]
async fn test_search_routing_does_not_match_sibling_folder_prefixes() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("search_routing_prefix")
		.disable_watcher()
		.build()
		.await?;

	// `docs` is a location that is not indexed, so searches in it use the ephemeral index.
	let docs = harness.temp_path().join("docs");
	tokio::fs::create_dir_all(&docs).await?;
	tokio::fs::write(docs.join("loose.txt"), "loose").await?;
	rpc(
		&harness,
		"action:locations.add.input",
		serde_json::json!({
			"path": WingPath::local(docs.clone()),
			"name": "Docs",
			"mode": "None",
			"job_policies": null,
		}),
	)
	.await?;

	// `docs-archive` is fully indexed.
	let archive = harness.create_test_location("docs-archive").await?;
	archive.write_file("ledger.txt", "ledger").await?;
	archive.index("Archive", IndexMode::Shallow).await?;

	let path_search = |path: std::path::PathBuf| FileSearchInput {
		query: "ledger".to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(path),
		},
		mode: SearchMode::Normal,
		filters: SearchFilters::default(),
		sort: SortOptions::default(),
		pagination: PaginationOptions::default(),
	};
	let in_archive = execute_search(&harness, path_search(archive.path().to_path_buf())).await?;
	assert_eq!(
		in_archive.index_type,
		IndexType::Persistent,
		"docs-archive is indexed; the docs location must not claim it"
	);
	assert_eq!(names_of(&in_archive), ["ledger"]);

	// The location that is not indexed is still searched through the ephemeral index.
	index_ephemeral(&harness, docs.clone(), IndexScope::Recursive).await?;
	let mut loose = path_search(docs.clone());
	loose.query = "loose".to_string();
	let in_docs = execute_search(&harness, loose.clone()).await?;
	assert_eq!(in_docs.index_type, IndexType::Ephemeral);
	assert_eq!(in_docs.results.len(), 1);

	// Nothing records the copies of a file outside the index, so no answer about them has it.
	for filters in [
		SearchFilters {
			at_risk: Some(true),
			..Default::default()
		},
		SearchFilters {
			not_on_volumes: Some(vec![uuid::Uuid::new_v4()]),
			..Default::default()
		},
	] {
		loose.filters = filters;
		let unproven = execute_search(&harness, loose.clone()).await?;
		assert_eq!(unproven.index_type, IndexType::Ephemeral);
		assert!(unproven.results.is_empty(), "{:?}", loose.filters);
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_redundancy_and_date_filters_narrow_persistent_results() -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	let harness = IndexingHarnessBuilder::new("search_redundancy_filters")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("single-copy").await?;
	location.write_file("budget plan.txt", "numbers").await?;
	location.write_file("trip plan.txt", "places").await?;
	let single = location
		.index("Single copy", IndexMode::Content)
		.await?
		.uuid;
	let elsewhere = harness.create_test_location("elsewhere").await?;
	elsewhere
		.write_file("other plan.txt", "elsewhere stuff")
		.await?;
	let elsewhere = elsewhere.index("Elsewhere", IndexMode::Content).await?.uuid;

	// Every file lives on one volume, the one the test folder is on.
	let db = harness.library.db().conn();
	let entry = wing_core::infra::db::entities::entry::Entity::find()
		.filter(wing_core::infra::db::entities::entry::Column::Name.eq("budget plan"))
		.one(db)
		.await?
		.expect("budget plan is indexed");
	let volume = wing_core::infra::db::entities::volume::Entity::find_by_id(
		entry.volume_id.expect("indexed files record their volume"),
	)
	.one(db)
	.await?
	.expect("volume row");

	let search = |filters: SearchFilters| FileSearchInput {
		query: "plan".to_string(),
		scope: SearchScope::Library,
		mode: SearchMode::Normal,
		filters,
		sort: SortOptions::default(),
		pagination: PaginationOptions::default(),
	};
	let count = |filters: SearchFilters| {
		let input = search(filters);
		let harness = &harness;
		async move { anyhow::Ok(execute_search(harness, input).await?.results.len()) }
	};

	assert_eq!(count(SearchFilters::default()).await?, 3);
	let cases: Vec<(SearchFilters, usize)> = vec![
		(
			SearchFilters {
				at_risk: Some(true),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				at_risk: Some(false),
				..Default::default()
			},
			0,
		),
		(
			SearchFilters {
				min_volume_count: Some(2),
				..Default::default()
			},
			0,
		),
		(
			SearchFilters {
				max_volume_count: Some(1),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				on_volumes: Some(vec![volume.uuid]),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				not_on_volumes: Some(vec![volume.uuid]),
				..Default::default()
			},
			0,
		),
		(
			SearchFilters {
				not_on_volumes: Some(vec![uuid::Uuid::new_v4()]),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				file_types: Some(vec!["TXT".to_string()]),
				size_range: Some(SizeRangeFilter {
					min: Some(1),
					max: Some(6),
				}),
				..Default::default()
			},
			1,
		),
		(
			SearchFilters {
				date_range: Some(DateRangeFilter {
					field: DateField::IndexedAt,
					start: Some(wing_core::timestamp::Timestamp::now() - ::time::Duration::days(1)),
					end: Some(wing_core::timestamp::Timestamp::now() + ::time::Duration::days(1)),
				}),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				date_range: Some(DateRangeFilter {
					field: DateField::CreatedAt,
					start: Some(wing_core::timestamp::Timestamp::now() + ::time::Duration::days(1)),
					end: None,
				}),
				..Default::default()
			},
			0,
		),
		(
			SearchFilters {
				date_range: Some(DateRangeFilter {
					field: DateField::AccessedAt,
					start: None,
					end: Some(
						wing_core::timestamp::Timestamp::now() - ::time::Duration::days(365 * 100),
					),
				}),
				..Default::default()
			},
			0,
		),
		(
			SearchFilters {
				locations: Some(vec![single]),
				..Default::default()
			},
			2,
		),
		(
			SearchFilters {
				locations: Some(vec![single, elsewhere]),
				..Default::default()
			},
			3,
		),
		(
			SearchFilters {
				locations: Some(vec![uuid::Uuid::new_v4()]),
				..Default::default()
			},
			0,
		),
	];
	for (filters, expected) in cases {
		let described = format!("{filters:?}");
		assert_eq!(count(filters).await?, expected, "{described}");
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn background_search_matches_direct_results_and_signals_readiness() -> anyhow::Result<()> {
	use wing_core::infra::event::Event;
	use wing_core::ops::search::job::{SearchPhase, SearchReceipt, SearchSnapshot};
	let harness = IndexingHarnessBuilder::new("background_search")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("reports").await?;
	for i in 0..40 {
		folder
			.write_file(&format!("ledger-{i:03}.txt"), "abcd")
			.await?;
	}
	folder.write_file("ledger-other.jpg", "abcdef").await?;
	let location = folder.index("Reports", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::comprehensive("ledger".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.filters.file_types = Some(vec!["txt".into()]);
	input.pagination = PaginationOptions {
		offset: 3,
		limit: 25,
	};
	let reference = execute_search(&harness, input.clone()).await?;
	assert_eq!(reference.files.len(), 25);
	let mut events = harness.core.context.events.subscribe();
	let receipt: SearchReceipt = serde_json::from_value(
		rpc(
			&harness,
			"action:search.start.input",
			serde_json::json!({"search":input}),
		)
		.await?,
	)?;
	let id = receipt.query_id;
	assert_ne!(receipt.job_id, id);
	tokio::time::timeout(Duration::from_secs(15),events.recv_filtered(|e| matches!(e,Event::SearchResultsReady{library_id,query_id} if *library_id==harness.library.id() && *query_id==id))).await??;
	for _ in 0..2 {
		let snapshot: SearchSnapshot = serde_json::from_value(
			rpc(
				&harness,
				"query:search.results",
				serde_json::json!({"query_id":id}),
			)
			.await?,
		)?;
		assert_eq!(snapshot.phase, SearchPhase::Complete);
		assert_eq!(snapshot.revision, 3, "running, preview, complete");
		let output = snapshot.output.unwrap();
		assert_eq!(output.search_id, id);
		assert_eq!(names_of(&output), names_of(&reference));
		assert_eq!(output.total_found, reference.total_found);
		assert_eq!(output.facets.file_types, reference.facets.file_types);
	}
	assert_eq!(
		rpc(
			&harness,
			"action:search.cancel.input",
			serde_json::json!({"query_id":id})
		)
		.await?["cancelled"],
		false
	);
	assert!(rpc(
		&harness,
		"query:search.results",
		serde_json::json!({"query_id":uuid::Uuid::new_v4()})
	)
	.await
	.is_err());
	input.pagination.limit = 0;
	assert!(rpc(
		&harness,
		"action:search.start.input",
		serde_json::json!({"search":input})
	)
	.await
	.is_err());
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn background_search_cancels_before_a_blocked_read_completes() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("cancel_search")
		.disable_watcher()
		.build()
		.await?;
	let pool = harness.library.db().conn().get_sqlite_connection_pool();
	let mut connections = Vec::new();
	for _ in 0..pool.options().get_max_connections() {
		connections.push(pool.acquire().await?);
	}
	let request = serde_json::json!({"search":FileSearchInput::simple("ledger".into())});
	let receipt = rpc(&harness, "action:search.start.input", request).await?;
	let key = serde_json::json!({"query_id":receipt["query_id"]});
	let cancel = rpc(&harness, "action:search.cancel.input", key.clone()).await?;
	assert_eq!(cancel["cancelled"], true);
	drop(connections);
	let state = rpc(&harness, "query:search.results", key.clone()).await?;
	assert_eq!(state["phase"], "Cancelled");
	assert!(state["output"].is_null());
	assert_eq!(
		rpc(&harness, "action:search.cancel.input", key).await?["cancelled"],
		false
	);
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn location_rules_survive_reload_and_apply_on_rescan() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("location_rules")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("documents").await?;
	folder.write_file("visible.txt", "base").await?;
	let location = folder.index("Reports", IndexMode::Shallow).await?;
	let update = "action:locations.update.input";
	let rules = wing_core::ops::indexing::RuleToggles {
		no_hidden: true,
		..Default::default()
	};
	rpc(
		&harness,
		update,
		serde_json::json!({"id":location.uuid,"index_mode":"Content","job_policies":{"indexing":rules}}),
	)
	.await?;
	let saved = rpc(&harness, "query:locations.list", serde_json::Value::Null).await?;
	let record = &saved["locations"][0];
	assert_eq!(record["index_mode"], "Content");
	assert_eq!(record["job_policies"]["indexing"]["no_hidden"], true);
	folder.write_file(".hidden.txt", "hidden").await?;
	folder.write_file("included.txt", "visible").await?;
	location.reindex().await?;
	let rows = location.get_all_entries().await?;
	assert!(rows.iter().any(|e| e.name == "included"));
	assert!(!rows.iter().any(|e| e.name == ".hidden"));
	assert!(rpc(
		&harness,
		update,
		serde_json::json!({"id":location.uuid,"index_mode":"None"})
	)
	.await
	.is_err());
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn semantic_context_promotes_related_names_before_paging() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("semantic_context")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("receipts").await?;
	for name in [
		"invoice-guitar.txt",
		"invoice-piano.txt",
		"invoice-pagamento.txt",
		"invoice-payment.jpg",
		"payment.txt",
	] {
		folder.write_file(name, "data").await?;
	}
	let location = folder.index("Receipts", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::simple("invoice".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.filters.file_types = Some(vec!["txt".into()]);
	input.mode = SearchMode::Fast;
	let fast = execute_search(&harness, input.clone()).await?;
	assert_eq!(fast.total_found, 3);
	assert!(fast
		.results
		.iter()
		.all(|r| r.score_breakdown.semantic_score.is_none()));
	for mode in [SearchMode::Normal, SearchMode::Full] {
		input.mode = mode;
		input.pagination = PaginationOptions {
			limit: 10,
			offset: 0,
		};
		let all = execute_search(&harness, input.clone()).await?;
		assert_eq!(all.total_found, fast.total_found);
		assert_eq!(all.facets.file_types, fast.facets.file_types);
		assert_eq!(all.results[0].file.name, "invoice-pagamento");
		assert_eq!(all.results[0].score_breakdown.semantic_score, Some(1.0));
		assert_eq!(all.results[1].score_breakdown.semantic_score, Some(0.0));
		for (offset, hit) in all.results.iter().enumerate() {
			assert_eq!(hit.score, hit.score_breakdown.final_score);
			input.pagination = PaginationOptions {
				limit: 1,
				offset: offset as u32,
			};
			let page = execute_search(&harness, input.clone()).await?;
			assert_eq!(page.results[0].file.name, hit.file.name);
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "local ranking benchmark on an isolated library"]
async fn benchmark_semantic_search() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("semantic_bench")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("bench").await?;
	for i in 0..1000 {
		let topic = if i % 10 == 9 { "pagamento" } else { "guitar" };
		folder
			.write_file(&format!("invoice-{topic}-{i:04}.txt"), "data")
			.await?;
	}
	let location = folder.index("Bench", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::simple("invoice".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.pagination.limit = 10;
	for mode in [SearchMode::Fast, SearchMode::Normal] {
		input.mode = mode;
		let mut times = Vec::new();
		for i in 0..12 {
			let start = std::time::Instant::now();
			let page = execute_search(&harness, input.clone()).await?;
			let elapsed = start.elapsed().as_micros();
			assert_eq!(page.total_found, 1000);
			let hits = page
				.results
				.iter()
				.filter(|r| r.file.name.contains("pagamento"))
				.count();
			if matches!(input.mode, SearchMode::Normal) {
				assert_eq!(hits, 10);
			}
			if i > 0 {
				times.push(elapsed);
			}
			if i == 11 {
				times.sort_unstable();
				eprintln!(
					"SEARCH-002 {:?} median_us={} relevant_at_10={hits} samples_us={times:?}",
					input.mode, times[5]
				);
			}
		}
	}
	Ok(())
}

#[tokio::test]
#[ignore = "requires WINGDRIVE_SEARCH_VECTORS exported from all-MiniLM-L6-v2"]
async fn local_word_vectors_rank_an_unlisted_topic() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("semantic_vectors")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("vectors").await?;
	for name in ["ocean-keyboard.txt", "ocean-sea.txt", "sea.txt"] {
		folder.write_file(name, "data").await?;
	}
	let location = folder.index("Vectors", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::simple("ocean".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	let output = execute_search(&harness, input).await?;
	assert_eq!(output.total_found, 2);
	let hits = output.results;
	assert_eq!(hits[0].file.name, "ocean-sea");
	let scores: Vec<_> = hits
		.iter()
		.map(|hit| hit.score_breakdown.semantic_score.unwrap())
		.collect();
	eprintln!("SEARCH-002 ocean sea={} keyboard={}", scores[0], scores[1]);
	assert!(scores[0] > scores[1]);
	let mut related = FileSearchInput::simple("ocean".into());
	related.mode = SearchMode::Semantic;
	related.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	let semantic = execute_search(&harness, related).await?;
	assert!(semantic.results.iter().any(|r| r.file.name == "sea"));
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn repository_content_scope_cache_and_invalidation() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("repo_content")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("archive").await?;
	folder
		.write_file("opaque.txt", "pagamento de boleto")
		.await?;
	folder.write_file("from-name-invoice.md", "").await?;
	folder.write_file("other.txt", "guitar").await?;
	let location = folder.index("Archive", IndexMode::Deep).await?;
	let sibling = harness.create_test_location("sibling").await?;
	sibling.write_file("payment.txt", "guitar").await?;
	sibling.write_file("else.txt", "pagamento").await?;
	let other = sibling.index("Sibling", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::simple("invoice".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.mode = SearchMode::Semantic;
	input.filters.file_types = Some(vec!["txt".into()]);
	let result = execute_search(&harness, input.clone()).await?;
	assert_eq!(names_of(&result), ["opaque"]);
	assert_eq!(result.results[0].score_breakdown.semantic_score, Some(1.0));
	let pool = harness.library.db().conn().get_sqlite_connection_pool();
	let count =
		|| sqlx::query_scalar::<_, i64>("SELECT count(*) FROM search_vectors").fetch_one(pool);
	assert_eq!(count().await?, 3);
	sqlx::query("CREATE TRIGGER test_no_rewrite BEFORE INSERT ON search_vectors BEGIN SELECT RAISE(ABORT,'warm query rewrote vector'); END").execute(pool).await?;
	assert_eq!(
		names_of(&execute_search(&harness, input.clone()).await?),
		["opaque"]
	);
	sqlx::query("DROP TRIGGER test_no_rewrite")
		.execute(pool)
		.await?;
	let mut by_path = input.clone();
	by_path.scope = SearchScope::Path {
		path: WingPath::local(folder.path().to_path_buf()),
	};
	assert_eq!(
		names_of(&execute_search(&harness, by_path).await?),
		["opaque"]
	);
	let mut secondary = input.clone();
	secondary.scope = SearchScope::Location {
		location_id: other.uuid,
	};
	assert_eq!(
		names_of(&execute_search(&harness, secondary).await?),
		["payment"]
	);
	assert_eq!(count().await?, 5);
	sqlx::query("UPDATE entries SET name='renamed' WHERE name='opaque'")
		.execute(pool)
		.await?;
	assert_eq!(count().await?, 4);
	sqlx::query("DELETE FROM entries WHERE name='other'")
		.execute(pool)
		.await?;
	assert_eq!(count().await?, 3);
	sqlx::query("UPDATE locations SET index_mode='shallow' WHERE id=?")
		.bind(location.db_id)
		.execute(pool)
		.await?;
	assert_eq!(count().await?, 2);
	assert!(execute_search(&harness, input).await?.results.is_empty());
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn repository_background_search_and_pagination() -> anyhow::Result<()> {
	use wing_core::ops::search::job::{SearchPhase, SearchReceipt, SearchSnapshot};
	let harness = IndexingHarnessBuilder::new("repo_async")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("files").await?;
	for file in ["payment.txt", "recibo.txt", "hotel.txt"] {
		folder.write_file(file, "data").await?;
	}
	let location = folder.index("Files", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::simple("invoice".into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.mode = SearchMode::Semantic;
	let page = execute_search(&harness, input.clone()).await?;
	assert_eq!(page.total_found, 2);
	input.pagination = PaginationOptions {
		limit: 1,
		offset: 1,
	};
	let receipt: SearchReceipt = serde_json::from_value(
		rpc(
			&harness,
			"action:search.start.input",
			serde_json::json!({"search":input}),
		)
		.await?,
	)?;
	let mut revision = None::<u32>;
	for _ in 0..8 {
		let snap: SearchSnapshot = serde_json::from_value(
			rpc(
				&harness,
				"query:search.results",
				serde_json::json!({"query_id":receipt.query_id,"after":revision}),
			)
			.await?,
		)?;
		if snap.phase == SearchPhase::Complete {
			let output = snap.output.unwrap();
			assert_eq!(output.total_found, 2);
			assert_eq!(output.results[0].file.id, page.results[1].file.id);
			harness.shutdown().await?;
			return Ok(());
		}
		revision = Some(snap.revision);
	}
	anyhow::bail!("semantic search did not complete")
}

#[tokio::test]
async fn workspace_keeps_private_state_and_rejects_stale_windows() -> anyhow::Result<()> {
	use serde_json::json;
	let harness = IndexingHarnessBuilder::new("search_workspace")
		.disable_watcher()
		.build()
		.await?;
	let read = "query:search.workspace";
	let save = "action:search.save_workspace.input";
	let mut state = rpc(&harness, read, json!(null)).await?;
	assert_eq!(state["history_limit"], 0);
	state["recent"] = json!(["never-store-this"]);
	rpc(&harness, save, state.clone()).await?;
	assert!(rpc(&harness, save, state).await.is_err());
	let mut state = rpc(&harness, read, json!(null)).await?;
	assert_eq!(state["recent"], json!([]));
	state["history_limit"] = json!(1);
	state["recent"] = json!(["latest", "earlier"]);
	state["library_id"] = json!(uuid::Uuid::new_v4());
	assert!(rpc(&harness, save, state.clone()).await.is_err());
	state["library_id"] = json!(harness.library.id());
	rpc(&harness, save, state).await?;
	let mut state = rpc(&harness, read, json!(null)).await?;
	assert_eq!(state["recent"], json!(["latest"]));
	state["history_limit"] = json!(0);
	rpc(&harness, save, state).await?;
	assert_eq!(rpc(&harness, read, json!(null)).await?["recent"], json!([]));
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn filename_expression_matches_background_page() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("search_operators")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("reports").await?;
	for name in [
		"tax report.txt",
		"tax report old.txt",
		"tax.txt",
		"invoice.txt",
		"invoice.jpg",
		"invoice2.txt",
	] {
		folder.write_file(name, "test").await?;
	}
	let location = folder.index("Reports", IndexMode::Shallow).await?;
	let mut input = FileSearchInput::comprehensive(r#""tax report" AND NOT old OR invoice"#.into());
	input.scope = SearchScope::Location {
		location_id: location.uuid,
	};
	input.filters.file_types = Some(vec!["txt".into()]);
	input.sort = SortOptions {
		field: SortField::Name,
		direction: SortDirection::Asc,
	};
	input.pagination = PaginationOptions {
		offset: 1,
		limit: 2,
	};
	let direct = execute_search(&harness, input.clone()).await?;
	assert_eq!(direct.total_found, 3);
	assert_eq!(direct.files.len(), 2);
	assert_eq!(direct.files[0].name, "invoice2");
	assert_eq!(direct.files[1].name, "tax report");
	let receipt = rpc(
		&harness,
		"action:search.start.input",
		serde_json::json!({"search":input}),
	)
	.await?;
	tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			let snapshot = rpc(
				&harness,
				"query:search.results",
				serde_json::json!({"query_id":receipt["query_id"]}),
			)
			.await?;
			if !snapshot["output"].is_null() {
				let expected = serde_json::to_value(&direct)?;
				assert_eq!(snapshot["output"]["total_found"], expected["total_found"]);
				assert_eq!(snapshot["output"]["facets"], expected["facets"]);
				for i in 0..2 {
					assert_eq!(
						snapshot["output"]["files"][i]["id"],
						expected["files"][i]["id"]
					);
				}
				return Ok::<(), anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(30)).await;
		}
	})
	.await??;
	harness.shutdown().await?;
	Ok(())
}

/// The names a filter lists in a folder outside the index, sorted.
async fn unindexed(
	harness: &IndexingHarness,
	folder: &std::path::Path,
	query: &str,
	filters: SearchFilters,
) -> anyhow::Result<Vec<String>> {
	let input = FileSearchInput {
		query: query.to_string(),
		scope: SearchScope::Path {
			path: WingPath::local(folder),
		},
		mode: SearchMode::Fast,
		filters,
		sort: SortOptions {
			field: SortField::Name,
			direction: SortDirection::Asc,
		},
		pagination: PaginationOptions {
			limit: 50,
			offset: 0,
		},
	};
	let output = execute_search(harness, input).await?;
	assert_eq!(output.index_type, IndexType::Ephemeral);
	assert_eq!(output.total_found as usize, output.results.len());
	Ok(output
		.results
		.into_iter()
		.map(|result| match result.file.extension {
			Some(extension) => format!("{}.{extension}", result.file.name),
			None => result.file.name,
		})
		.collect())
}

/// SEARCH-006: only the index knows the tags, the locations and some dates of a file. These
/// filters were ignored in a folder outside of it, so that every file matched.
#[tokio::test]
async fn filters_outside_the_index_list_only_files_that_match() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("unindexed_filters")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.temp_path().join("outside");
	tokio::fs::create_dir_all(folder.join("folder.txt")).await?;
	tokio::fs::write(folder.join("a.txt"), "a").await?;
	tokio::fs::write(folder.join("b.jpg"), "b").await?;
	index_ephemeral(&harness, folder.clone(), IndexScope::Recursive).await?;
	let all = ["a.txt", "b.jpg", "folder.txt"];
	let some_id = Uuid::new_v4();
	let tags = |include: &[Uuid], exclude: &[Uuid]| SearchFilters {
		tags: Some(TagFilter {
			include: include.to_vec(),
			exclude: exclude.to_vec(),
		}),
		..Default::default()
	};
	let since = |field: DateField| SearchFilters {
		date_range: Some(DateRangeFilter {
			field,
			start: wing_core::timestamp::Timestamp::from_timestamp(1, 0),
			end: None,
		}),
		..Default::default()
	};
	let nothing: [&str; 0] = [];
	let cases: Vec<(&str, SearchFilters, &[&str])> = vec![
		("no filter", SearchFilters::default(), &all),
		("tag", tags(&[some_id], &[]), &nothing),
		// Only an indexed file can have a tag or be a favorite.
		("without a tag", tags(&[], &[some_id]), &all),
		("empty tags", tags(&[], &[]), &all),
		(
			"location",
			SearchFilters {
				locations: Some(vec![some_id]),
				..Default::default()
			},
			&nothing,
		),
		(
			"no location chosen",
			SearchFilters {
				locations: Some(vec![]),
				..Default::default()
			},
			&all,
		),
		(
			"favorite",
			SearchFilters {
				favorite: Some(true),
				..Default::default()
			},
			&nothing,
		),
		(
			"not a favorite",
			SearchFilters {
				favorite: Some(false),
				..Default::default()
			},
			&all,
		),
		("indexed since", since(DateField::IndexedAt), &nothing),
		("accessed since", since(DateField::AccessedAt), &nothing),
		("modified since", since(DateField::ModifiedAt), &all),
		// As in the index, a folder has no extension and no kind of content.
		(
			"extension",
			SearchFilters {
				file_types: Some(vec!["TXT".into()]),
				..Default::default()
			},
			&["a.txt"],
		),
		(
			"content",
			SearchFilters {
				content_types: Some(vec![ContentKind::Image]),
				..Default::default()
			},
			&["b.jpg"],
		),
		(
			"no type chosen",
			SearchFilters {
				file_types: Some(vec![]),
				content_types: Some(vec![]),
				..Default::default()
			},
			&all,
		),
	];
	for (name, filters, expected) in cases {
		let found = unindexed(&harness, &folder, "", filters.clone()).await?;
		assert_eq!(found, expected, "{name}");
		// The same with a query.
		let found = unindexed(&harness, &folder, "a", filters).await?;
		let expected: Vec<_> = expected.iter().filter(|file| **file == "a.txt").collect();
		assert_eq!(
			found.iter().collect::<Vec<_>>(),
			expected,
			"{name}, by name"
		);
	}
	harness.shutdown().await
}

/// SEARCH-006: the interface sorted by size when asked for the type. Files of one type stay
/// together in both directions, whichever index answers, and so they do across pages.
#[tokio::test]
async fn sorting_by_type_groups_files_in_both_directions() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("sort_by_type")
		.disable_watcher()
		.build()
		.await?;
	let files = [
		"b.txt",
		"a.TXT",
		"c.txt",
		"z.jpg",
		"a.png",
		"m.jpg",
		"Makefile",
		"folder.jpg/",
	];
	let location = harness.create_test_location("indexed").await?;
	let outside = harness.temp_path().join("outside");
	for (index, file) in files.into_iter().enumerate() {
		for root in [location.path(), &outside] {
			match file.strip_suffix('/') {
				Some(folder) => tokio::fs::create_dir_all(root.join(folder)).await?,
				None => {
					tokio::fs::create_dir_all(root).await?;
					// Sizes in another order than types and names.
					tokio::fs::write(root.join(file), "x".repeat(index * 7 % 5 + 1)).await?;
				}
			}
		}
	}
	location.index("Indexed", IndexMode::Shallow).await?;
	index_ephemeral(&harness, outside.clone(), IndexScope::Recursive).await?;

	let ascending = [
		"folder.jpg",
		"Makefile",
		"m.jpg",
		"z.jpg",
		"a.png",
		"a.TXT",
		"b.txt",
		"c.txt",
	];
	let descending = [
		"folder.jpg",
		"a.TXT",
		"b.txt",
		"c.txt",
		"a.png",
		"m.jpg",
		"z.jpg",
		"Makefile",
	];
	for (root, index_type) in [
		(location.path(), IndexType::Persistent),
		(outside.as_path(), IndexType::Ephemeral),
	] {
		for (direction, expected) in [
			(SortDirection::Asc, ascending),
			(SortDirection::Desc, descending),
		] {
			let mut listed = Vec::new();
			for offset in [0, 3, 6] {
				let input = FileSearchInput {
					query: String::new(),
					scope: SearchScope::Path {
						path: WingPath::local(root),
					},
					mode: SearchMode::Fast,
					filters: SearchFilters::default(),
					sort: SortOptions {
						field: SortField::Type,
						direction: direction.clone(),
					},
					pagination: PaginationOptions { limit: 3, offset },
				};
				let page = execute_search(&harness, input).await?;
				assert_eq!(page.index_type, index_type);
				listed.extend(
					page.results
						.into_iter()
						.map(|result| match result.file.extension {
							Some(extension) => format!("{}.{extension}", result.file.name),
							None => result.file.name,
						}),
				);
			}
			assert_eq!(listed, expected, "{index_type:?} {direction:?}");
		}
	}
	harness.shutdown().await
}
