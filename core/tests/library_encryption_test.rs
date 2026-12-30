//! Password-protected library lifecycle against real SQLCipher files.

use std::time::Duration;

use tempfile::TempDir;
use wing_core::{
	infra::db::{cipher::LibraryPassword, Database},
	Core,
};

#[tokio::test]
async fn encrypted_library_reopens_only_with_the_password() {
	let dir = TempDir::new().unwrap();
	let core = Core::new(dir.path().to_owned()).await.unwrap();
	let secret = LibraryPassword::new("quotes ' ; and ação".into());
	assert_eq!(format!("{secret:?}"), "[redacted]");
	let library = core
		.libraries
		.create_library_with_password("Protected", None, core.context.clone(), Some(&secret))
		.await
		.unwrap();
	let path = library.path().to_owned();
	let id = library.id();
	let pool = library.db().conn().get_sqlite_connection_pool();
	sqlx::query("CREATE TABLE proof (item TEXT);")
		.execute(pool)
		.await
		.unwrap();
	sqlx::query("INSERT INTO proof VALUES ('wing-private-row-002')")
		.execute(pool)
		.await
		.unwrap();
	let mut first = pool.acquire().await.unwrap();
	let mut second = pool.acquire().await.unwrap();
	for conn in [&mut first, &mut second] {
		let row: String = sqlx::query_scalar("SELECT item FROM proof")
			.fetch_one(&mut **conn)
			.await
			.unwrap();
		assert_eq!(row, "wing-private-row-002");
		let algorithm: String = sqlx::query_scalar("PRAGMA cipher_kdf_algorithm")
			.fetch_one(&mut **conn)
			.await
			.unwrap();
		assert_eq!(algorithm, "PBKDF2_HMAC_SHA512");
	}
	drop((first, second));
	library.init_source_manager().await.unwrap();
	let sources = library.source_manager().unwrap().engine().sources();
	let schema = wing_archive::schema::parser::parse(
		r#"
[data_type]
id = "proof"
name = "Proof"
[models.item]
fields.title = "string"
fields.body = "text"
[search]
primary_model = "item"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#,
	)
	.unwrap();
	sources.create("fixture", &schema).await.unwrap();
	sources
		.open_with_migration("fixture", &schema)
		.await
		.unwrap();
	// An import keeps its records in a write-ahead log before the database gets them.
	let db = sources.open("fixture").await.unwrap();
	let mut writer = db.writer().await.unwrap();
	let fields = serde_json::json!({ "title": "wing-private-row-002" });
	writer.upsert("item", "1", &fields).await.unwrap();
	writer.commit().await.unwrap();
	let log = path.join("archive/sources/fixture/data.db-wal");
	assert!(tokio::fs::metadata(&log).await.unwrap().len() > 0);
	let mut salts = std::collections::HashSet::new();
	for file in [
		"library.db",
		"jobs.db",
		"archive/registry.db",
		"archive/sources/fixture/data.db",
	] {
		let bytes = tokio::fs::read(path.join(file)).await.unwrap();
		assert_ne!(&bytes[..16], b"SQLite format 3\0");
		assert!(salts.insert(bytes[..16].to_vec()));
	}
	for file in [
		"library.json",
		"library.db",
		"library.db-wal",
		"jobs.db",
		"jobs.db-wal",
		"archive/sources/fixture/data.db",
		"archive/sources/fixture/data.db-wal",
	] {
		if let Ok(bytes) = tokio::fs::read(path.join(file)).await {
			for marker in ["wing-private-row-002", "quotes ' ; and ação"] {
				assert!(
					!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
					"{file}"
				);
			}
		}
	}
	writer.finish().await.unwrap();
	drop(db);
	core.libraries.close_library(id).await.unwrap();
	drop(library);
	let missing = core
		.libraries
		.open_library(&path, core.context.clone())
		.await
		.err()
		.unwrap();
	assert!(
		missing.to_string().contains("password required"),
		"{missing}"
	);
	let wrong = LibraryPassword::new("wrong".into());
	let denied = tokio::time::timeout(
		Duration::from_secs(10),
		core.libraries
			.open_library_with_password(&path, core.context.clone(), Some(&wrong)),
	)
	.await
	.unwrap()
	.err()
	.unwrap();
	assert!(
		denied.to_string().contains("Incorrect library password"),
		"{denied}"
	);
	let reopened = core
		.libraries
		.open_library_with_password(&path, core.context.clone(), Some(&secret))
		.await
		.unwrap();
	assert_eq!(reopened.id(), id);
	reopened.init_source_manager().await.unwrap();
	let source = reopened
		.source_manager()
		.unwrap()
		.engine()
		.sources()
		.open("fixture")
		.await
		.unwrap();
	let items = source.list_items(10, 0).await.unwrap();
	assert_eq!(items[0].title, "wing-private-row-002");
	let row: String = sqlx::query_scalar("SELECT item FROM proof")
		.fetch_one(reopened.db().conn().get_sqlite_connection_pool())
		.await
		.unwrap();
	assert_eq!(row, "wing-private-row-002");
	core.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_passwords_never_create_a_plaintext_database() {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("library.db");
	for invalid in [
		String::new(),
		"  ".into(),
		"nul\0byte".into(),
		format!("x'{}'", "ab".repeat(32)),
	] {
		let key = LibraryPassword::new(invalid);
		assert!(Database::create_with_password(&path, Some(&key))
			.await
			.is_err());
		assert!(!path.exists());
	}
}
