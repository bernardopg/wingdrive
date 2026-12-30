//! # Slugs that two devices share
//!
//! `local://studio/home/ana` names a device by its slug, and a slug comes from the name of the
//! computer. When two members of a library have the same one in their `device.json`, the library
//! gives the second another. On the second device `studio` is then its own slug in `device.json` and
//! the slug of the first device in the library, so a delete of `local://studio/home/ana/a.txt`
//! deleted the file here instead of the one there.
//!
//! The paths of the daemon keep the two apart: a device whose slug is ambiguous goes by its ID, the
//! other one as well as this one (`WingPath::device_name`). So the shared slug is in no answer, and
//! an app sends back only names that have one meaning.
//!
//! What comes in can still have it: from a client of version 3.20 or earlier that means its own
//! computer, from a person who read the address on another computer, or from a job that such a
//! version saved. [`DeviceNames::receive`] gives every address the name that the core uses, by the
//! slugs of the library, and refuses the shared one.

use std::cell::RefCell;

use sea_orm::{ConnectionTrait, DbErr, EntityTrait, QuerySelect};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	device::{
		address_this_device_by_id, get_current_device_id, get_current_device_slug,
		is_addressed_by_id, own_slug,
	},
	domain::addressing::WingPath,
	infra::db::entities::device,
};

/// An address that can mean this device or another one.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AmbiguousDevice {
	#[error(
		"\"{slug}\" can mean this device or another one that is called {other}, so nothing was done. \
		 Write local://local/... for this device or local://{id}/... for the other one, or update the \
		 app that sent the address"
	)]
	Member {
		slug: String,
		other: String,
		id: Uuid,
	},
	#[error(
		"\"{0}\" can mean this device or another one, because a library has two devices with this name, \
		 so nothing was done. Write local://local/... for this device"
	)]
	Elsewhere(String),
}

/// The devices of one library, by the slugs that it gave them.
#[derive(Debug, Clone, Default)]
pub struct DeviceNames {
	members: Vec<Member>,
}

#[derive(Debug, Clone)]
struct Member {
	id: Uuid,
	slug: String,
	name: String,
}

impl DeviceNames {
	/// The names in the library of `db`.
	pub async fn load<C: ConnectionTrait>(db: &C) -> Result<Self, DbErr> {
		let rows: Vec<(Uuid, String, String)> = device::Entity::find()
			.select_only()
			.columns([
				device::Column::Uuid,
				device::Column::Slug,
				device::Column::Name,
			])
			.into_tuple()
			.all(db)
			.await?;
		look_for_own_slug(rows.iter().map(|(id, slug, _)| (*id, slug.as_str())));
		let members = rows
			.into_iter()
			.map(|(id, slug, name)| Member { id, slug, name })
			.collect();
		Ok(Self { members })
	}

	/// The names in an open library, or none without one.
	pub async fn of_library(context: &CoreContext, id: Option<Uuid>) -> Result<Self, DbErr> {
		let library = match id {
			Some(id) => context.get_library(id).await,
			None => None,
		};
		let Some(library) = library else {
			return Ok(Self::default());
		};
		let names = Self::load(library.db().conn()).await?;
		// A device that joined after the library was opened is in the lists already, so an address
		// with its slug has to find it.
		library.cache_devices(names.members.iter().map(|m| (m.slug.clone(), m.id)));
		Ok(names)
	}

	/// What the paths of the core call the device that `slug` names in this library.
	pub fn resolve(&self, slug: &str) -> Result<String, AmbiguousDevice> {
		let member = self.members.iter().find(|member| member.slug == slug);
		let is_own_slug = slug == own_slug();
		match member {
			Some(member) if member.id == get_current_device_id() => Ok(get_current_device_slug()),
			Some(member) if is_own_slug => Err(AmbiguousDevice::Member {
				slug: slug.to_string(),
				other: member.name.clone(),
				id: member.id,
			}),
			// Without a library nobody can be asked, but some library has two of them.
			None if is_own_slug && self.members.is_empty() && is_addressed_by_id() => {
				Err(AmbiguousDevice::Elsewhere(slug.to_string()))
			}
			// `local`, its ID and its own slug mean this device in every library.
			_ if is_own_slug || WingPath::physical(slug.to_string(), "").is_local() => {
				Ok(get_current_device_slug())
			}
			_ => Ok(slug.to_string()),
		}
	}

	/// Gives every address in `value`, which a client sent, the name that the core uses.
	pub fn receive(&self, value: &mut Value) -> Result<(), AmbiguousDevice> {
		let mut slugs = Vec::new();
		device_slugs(value, &mut slugs);
		for slug in slugs {
			*slug = self.resolve(slug)?;
		}
		Ok(())
	}

	/// Runs `read`, which decodes a job that this library saved. A version up to 3.20 can have saved
	/// it, and did not tell this device from another one with the same slug.
	pub fn read_saved<T>(&self, read: impl FnOnce() -> T) -> Result<T, AmbiguousDevice> {
		struct Reset;
		impl Drop for Reset {
			fn drop(&mut self) {
				SAVED.set(None);
			}
		}
		SAVED.set(Some(Saved {
			names: self.clone(),
			refused: None,
		}));
		let _reset = Reset;
		let read = read();
		// Kept apart from the errors of the decoder, which only have a text.
		match SAVED.take().and_then(|saved| saved.refused) {
			Some(ambiguous) => Err(ambiguous),
			None => Ok(read),
		}
	}
}

/// A saved job while it is decoded.
struct Saved {
	/// Of the library that saved it
	names: DeviceNames,
	refused: Option<AmbiguousDevice>,
}

thread_local! {
	static SAVED: RefCell<Option<Saved>> = const { RefCell::new(None) };
}

/// The device of an address that is decoded now.
pub(crate) fn decoded_slug(slug: String) -> Result<String, AmbiguousDevice> {
	SAVED.with_borrow_mut(|saved| match saved {
		Some(saved) => saved
			.names
			.resolve(&slug)
			.inspect_err(|ambiguous| saved.refused = Some(ambiguous.clone())),
		None => Ok(slug),
	})
}

/// Has this device go by its ID when one of the `devices` of a library is another one with the slug
/// of `device.json`.
pub(crate) fn look_for_own_slug<'a>(mut devices: impl Iterator<Item = (Uuid, &'a str)>) {
	let (this_device, slug) = (get_current_device_id(), own_slug());
	if devices.any(|(id, other)| other == slug && id != this_device) {
		address_this_device_by_id();
	}
}

/// Whether `value` has an address with a device in it.
pub fn has_addresses(value: &Value) -> bool {
	match value {
		Value::Array(values) => values.iter().any(has_addresses),
		Value::Object(fields) => fields
			.iter()
			.any(|(name, value)| name == "Physical" || has_addresses(value)),
		_ => false,
	}
}

/// The device of every `WingPath` in `value`.
fn device_slugs<'a>(value: &'a mut Value, found: &mut Vec<&'a mut String>) {
	match value {
		Value::Array(values) => values.iter_mut().for_each(|v| device_slugs(v, found)),
		Value::Object(fields) => {
			for (name, value) in fields {
				if name != "Physical" {
					device_slugs(value, found);
				} else if let Some(Value::String(slug)) = value.get_mut("device_slug") {
					found.push(slug);
				}
			}
		}
		_ => {}
	}
}
