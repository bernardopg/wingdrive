//! # Password-protected library databases
//!
//! SQLCipher keeps a random salt in each database header and derives the key
//! with PBKDF2. A password must be supplied again after the pool closes.

use std::sync::Arc;
use std::time::Duration;

use sea_orm::{DatabaseConnection, DbErr};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnectOptions;
use zeroize::Zeroize;

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LibraryPassword(String);

impl std::fmt::Debug for LibraryPassword {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("[redacted]")
	}
}

impl Drop for LibraryPassword {
	fn drop(&mut self) {
		self.0.zeroize();
	}
}

impl LibraryPassword {
	pub fn new(value: String) -> Self {
		Self(value)
	}

	pub(crate) fn validate(&self) -> Result<(), DbErr> {
		let s = &self.0;
		// SQLCipher interprets this syntax as a raw key and skips PBKDF2.
		let raw = matches!(s.len(), 67 | 99) && s.as_bytes()[..2].eq_ignore_ascii_case(b"x'");
		if s.trim().is_empty() || s.len() > 4096 || s.contains('\0') || raw {
			return Err(DbErr::Custom("Invalid library password".into()));
		}
		Ok(())
	}
}

pub(crate) async fn connect(
	url: &str,
	size: u32,
	password: Option<&LibraryPassword>,
) -> Result<DatabaseConnection, DbErr> {
	let Some(password) = password else {
		return super::connect_sqlite(url, size).await;
	};
	password.validate()?;

	let options = url
		.parse::<SqliteConnectOptions>()
		.map_err(|e| DbErr::Custom(e.to_string()))?
		.busy_timeout(Duration::from_secs(5));
	let pool = keyed_pool(password)
		.max_connections(size.max(1))
		.min_connections(1)
		.connect_with(options)
		.await
		.map_err(|_| {
			DbErr::Custom("Incorrect library password or unreadable encrypted database".into())
		})?;
	// Check the first page outside after_connect. SQLx retries hook failures,
	// which otherwise turns an incorrect password into a pool timeout.
	sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_schema")
		.fetch_one(&pool)
		.await
		.map_err(|_| {
			DbErr::Custom("Incorrect library password or unreadable encrypted database".into())
		})?;
	sqlx::query("PRAGMA journal_mode=WAL")
		.execute(&pool)
		.await
		.map_err(|e| DbErr::Custom(e.to_string()))?;
	Ok(sea_orm::SqlxSqliteConnector::from_sqlx_sqlite_pool(pool))
}

pub(crate) fn keyed_pool(password: &LibraryPassword) -> sqlx::sqlite::SqlitePoolOptions {
	let secret = Arc::new(password.clone());
	sqlx::sqlite::SqlitePoolOptions::new().after_connect(move |conn, _| {
		let secret = secret.clone();
		Box::pin(async move {
			{
				let mut handle = conn.lock_handle().await?;
				// SAFETY: the guard excludes SQLx's worker and the passphrase
				// stays alive through this call. No password enters SQL text.
				let rc = unsafe {
					libsqlite3_sys::sqlite3_key(
						handle.as_raw_handle().as_ptr(),
						secret.0.as_ptr().cast(),
						secret.0.len() as i32,
					)
				};
				if rc != libsqlite3_sys::SQLITE_OK {
					return Err(sqlx::Error::Protocol(
						"Failed to initialize SQLCipher".into(),
					));
				}
			}
			sqlx::raw_sql("PRAGMA temp_store=MEMORY;")
				.execute(&mut *conn)
				.await?;
			Ok(())
		})
	})
}
