//! # Public share grants
//!
//! One row per grant, kept after it ends so that an old sync event finds the
//! end instead of a gap. The row holds no secret: the token is stored as a hash,
//! and the password key stays in the key store of the device that created it.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.create_table(
				Table::create()
					.table(PublicShares::Table)
					.col(
						ColumnDef::new(PublicShares::Id)
							.integer()
							.not_null()
							.auto_increment()
							.primary_key(),
					)
					.col(
						ColumnDef::new(PublicShares::Uuid)
							.uuid()
							.not_null()
							.unique_key(),
					)
					.col(
						ColumnDef::new(PublicShares::TokenHash)
							.string()
							.not_null()
							.unique_key(),
					)
					.col(ColumnDef::new(PublicShares::OwnerDevice).uuid().not_null())
					.col(ColumnDef::new(PublicShares::Target).text().not_null())
					.col(
						ColumnDef::new(PublicShares::PasswordRequired)
							.boolean()
							.not_null(),
					)
					.col(
						ColumnDef::new(PublicShares::ExpiresAt)
							.timestamp_with_time_zone()
							.null(),
					)
					.col(
						ColumnDef::new(PublicShares::RevokedAt)
							.timestamp_with_time_zone()
							.null(),
					)
					.col(ColumnDef::new(PublicShares::RevokedReason).string().null())
					.col(
						ColumnDef::new(PublicShares::CreatedAt)
							.timestamp_with_time_zone()
							.not_null(),
					)
					.col(
						ColumnDef::new(PublicShares::UpdatedAt)
							.timestamp_with_time_zone()
							.not_null(),
					)
					.col(ColumnDef::new(PublicShares::Announced).boolean().not_null())
					.to_owned(),
			)
			.await
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.drop_table(Table::drop().table(PublicShares::Table).to_owned())
			.await
	}
}

#[derive(DeriveIden)]
enum PublicShares {
	Table,
	Id,
	Uuid,
	TokenHash,
	OwnerDevice,
	Target,
	PasswordRequired,
	ExpiresAt,
	RevokedAt,
	RevokedReason,
	CreatedAt,
	UpdatedAt,
	Announced,
}
