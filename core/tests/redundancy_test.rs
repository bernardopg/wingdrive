//! Redundancy numbers against a known manifest.
//!
//! The files are real and indexed with content hashes. The disks are fixtures, because a test
//! cannot plug one in: each location is assigned to a volume row with a physical disk and a
//! connection state. `Manifest::expected` counts copies with plain sets, without the SQL under
//! test, and every number and every listed file is compared with it.
//!
//! ```bash
//! cargo test -p wing-core --test redundancy_test -- --test-threads=1
//! ```

mod helpers;

use std::{
	collections::{BTreeMap, BTreeSet},
	time::Duration,
};

use anyhow::Result;
use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle, TwoDeviceHarnessBuilder};
use sea_orm::{
	ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
	QueryFilter, Set, Statement,
};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	infra::{
		daemon::rpc::RpcServer,
		db::entities::volume,
		sync::{ChangeType, Syncable},
	},
	location::IndexMode,
	timestamp::Timestamp,
};

const STATUSES: [&str; 5] = [
	"AtRisk",
	"Redundant",
	"OfflineCopy",
	"UnknownDisk",
	"Unhashed",
];

/// A volume of the fixture: `(name, physical disk, connected)`.
type Disk = (&'static str, Option<&'static str>, bool);

/// One file on record: the volume that holds it, its UUID, its size and its content, `None`
/// without a hash.
#[derive(Clone, Debug)]
struct Copy {
	volume: String,
	id: Uuid,
	size: i64,
	content: Option<String>,
}

/// Files and bytes, with the files by UUID.
#[derive(Default, Debug, PartialEq)]
struct Group {
	files: BTreeSet<Uuid>,
	bytes: i64,
}

struct Manifest {
	disks: Vec<Disk>,
	copies: Vec<Copy>,
}

impl Manifest {
	fn volumes_with(&self, content: &str) -> BTreeSet<&str> {
		self.copies
			.iter()
			.filter(|copy| copy.content.as_deref() == Some(content))
			.map(|copy| copy.volume.as_str())
			.collect()
	}

	/// Number of physical disks that are known to hold a content, at least one.
	fn proven_copies(&self, content: &str) -> usize {
		let volumes = self.volumes_with(content);
		let known: BTreeSet<_> = self
			.disks
			.iter()
			.filter(|(name, ..)| volumes.contains(name))
			.filter_map(|(_, disk, _)| *disk)
			.collect();
		known.len().max(1)
	}

	fn status(&self, copy: &Copy) -> &'static str {
		let Some(content) = &copy.content else {
			return "Unhashed";
		};
		let volumes = self.volumes_with(content);
		let holders: Vec<&Disk> = self
			.disks
			.iter()
			.filter(|(name, ..)| volumes.contains(name))
			.collect();
		let connected: BTreeSet<_> = holders
			.iter()
			.filter(|(.., connected)| *connected)
			.filter_map(|(_, disk, _)| *disk)
			.collect();
		if connected.len() >= 2 {
			"Redundant"
		} else if self.proven_copies(content) >= 2 {
			"OfflineCopy"
		} else if holders.len() >= 2 && holders.iter().any(|(_, disk, _)| disk.is_none()) {
			"UnknownDisk"
		} else {
			"AtRisk"
		}
	}

	/// The files that match, with each content's bytes counted once.
	fn group(&self, matches: impl Fn(&Copy) -> bool) -> Group {
		let mut group = Group::default();
		let mut counted = BTreeSet::new();
		for copy in self.copies.iter().filter(|copy| matches(copy)) {
			group.files.insert(copy.id);
			if copy
				.content
				.as_ref()
				.is_none_or(|content| counted.insert(content))
			{
				group.bytes += copy.size;
			}
		}
		group
	}

	fn expected(&self, status: &str, volume: Option<&str>) -> Group {
		self.group(|copy| {
			self.status(copy) == status && volume.is_none_or(|volume| copy.volume == volume)
		})
	}

	fn file(&self, id: Uuid) -> &Copy {
		self.copies.iter().find(|copy| copy.id == id).unwrap()
	}
}

/// A library whose locations stand for volumes.
struct Fixture<'a> {
	harness: &'a IndexingHarness,
	locations: BTreeMap<&'static str, LocationHandle<'a>>,
	volumes: BTreeMap<&'static str, Uuid>,
	disks: Vec<Disk>,
}

impl<'a> Fixture<'a> {
	async fn new(
		harness: &'a IndexingHarness,
		disks: Vec<Disk>,
		files: &[(&'static str, &[(&str, &str)])],
	) -> Result<Self> {
		// Detection does not know the disks of the fixture and would mark them offline.
		harness.core.services.stop_volume_monitor().await?;
		let mut fixture = Self {
			harness,
			locations: BTreeMap::new(),
			volumes: BTreeMap::new(),
			disks,
		};
		for (name, files) in files {
			// The harness keeps the library in "data".
			let location = harness
				.create_test_location(&format!("volume-{name}"))
				.await?;
			for (path, contents) in *files {
				location.write_file(path, contents).await?;
			}
			fixture
				.locations
				.insert(name, location.index(name, IndexMode::Content).await?);
		}
		for (name, disk, connected) in fixture.disks.clone() {
			let now = Timestamp::now();
			let row = volume::ActiveModel {
				uuid: Set(Uuid::new_v4()),
				device_id: Set(harness.device_id),
				fingerprint: Set(name.into()),
				display_name: Set(Some(name.into())),
				tracked_at: Set(now),
				last_seen_at: Set(now),
				is_online: Set(connected),
				// "hidden" is a mount the sidebar leaves out, and it holds files all the same.
				is_user_visible: Set(Some(name != "hidden")),
				physical_disk: Set(disk.map(Into::into)),
				..Default::default()
			}
			.insert(fixture.db())
			.await?;
			fixture.volumes.insert(name, row.uuid);
		}
		fixture.place().await?;
		Ok(fixture)
	}

	fn db(&self) -> &DatabaseConnection {
		self.harness.library.db().conn()
	}

	/// Put the entries of each location on its volume. Indexing puts them on the real one.
	async fn place(&self) -> Result<()> {
		for (name, location) in &self.locations {
			self.db()
				.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					"UPDATE entries SET volume_id = (SELECT id FROM volumes WHERE uuid = ?)
					 WHERE id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?)",
					[self.volumes[name].into(), location.entry_id.into()],
				))
				.await?;
		}
		Ok(())
	}

	async fn connect(&mut self, name: &str, connected: bool) -> Result<()> {
		let mut row: volume::ActiveModel = volume::Entity::find()
			.filter(volume::Column::Uuid.eq(self.volumes[name]))
			.one(self.db())
			.await?
			.unwrap()
			.into();
		row.is_online = Set(connected);
		row.update(self.db()).await?;
		for disk in &mut self.disks {
			if disk.0 == name {
				disk.2 = connected;
			}
		}
		Ok(())
	}

	/// What is on record, read from the files on disk and not from the index, except for the UUID.
	async fn manifest(&self) -> Result<Manifest> {
		let mut copies = Vec::new();
		for (name, location) in &self.locations {
			for entry in location.get_all_entries().await? {
				if entry.kind != 0 {
					continue;
				}
				let file = match &entry.extension {
					Some(extension) => format!("{}.{extension}", entry.name),
					None => entry.name.clone(),
				};
				let contents = std::fs::read_to_string(location.path.join(&file))?;
				copies.push(Copy {
					volume: name.to_string(),
					id: entry.uuid.unwrap(),
					size: contents.len() as i64,
					content: entry.content_id.map(|_| contents),
				});
			}
		}
		Ok(Manifest {
			disks: self.disks.clone(),
			copies,
		})
	}

	async fn rpc(&self, method: &str, payload: Value) -> Result<Value> {
		RpcServer::execute_json_operation(
			method,
			Some(self.harness.library.id()),
			payload,
			&self.harness.core,
		)
		.await
		.map_err(anyhow::Error::msg)
	}

	/// Read every page of a drill-down, a few files at a time.
	async fn list(&self, filters: Value, sort: Value) -> Result<Vec<Uuid>> {
		const PAGE: usize = 3;
		let mut listed = Vec::new();
		loop {
			let page = self
				.rpc(
					"query:search.files",
					json!({
						"query": "", "scope": "Library", "mode": "Fast", "filters": filters,
						"sort": sort, "pagination": {"limit": PAGE, "offset": listed.len()},
					}),
				)
				.await?;
			let files = page["files"].as_array().unwrap();
			listed.extend(
				files
					.iter()
					.map(|file| file["id"].as_str().unwrap().parse::<Uuid>().unwrap()),
			);
			let total = page["total_found"].as_u64().unwrap() as usize;
			if files.len() < PAGE {
				assert_eq!(listed.len(), total, "every page together is the total");
				return Ok(listed);
			}
			assert!(listed.len() <= total, "more files than the total: {page}");
		}
	}

	async fn listed(&self, filters: Value) -> Result<BTreeSet<Uuid>> {
		let files = self
			.list(filters, json!({"field": "Name", "direction": "Asc"}))
			.await?;
		let unique: BTreeSet<Uuid> = files.iter().copied().collect();
		assert_eq!(unique.len(), files.len(), "no page repeats a file");
		Ok(unique)
	}

	/// Compare the summary and every drill-down with the files on disk.
	async fn check(&self) -> Result<Value> {
		let manifest = self.manifest().await?;
		let summary = self.rpc("query:redundancy.summary", json!({})).await?;
		let totals = &summary["library_totals"];

		for (status, files, bytes) in [
			("AtRisk", "at_risk_file_count", "at_risk_bytes"),
			("Redundant", "redundant_file_count", "redundant_bytes"),
			(
				"OfflineCopy",
				"offline_copy_file_count",
				"offline_copy_bytes",
			),
			(
				"UnknownDisk",
				"unknown_disk_file_count",
				"unknown_disk_bytes",
			),
			("Unhashed", "unhashed_file_count", "unhashed_bytes"),
		] {
			let expected = manifest.expected(status, None);
			assert_eq!(totals[files], expected.files.len(), "{status} files");
			assert_eq!(
				totals[format!("total_{bytes}")],
				expected.bytes,
				"{status} bytes"
			);
			let listed = self.listed(json!({ "redundancy": [status] })).await?;
			assert_eq!(listed, expected.files, "{status} drill-down");

			for (name, uuid) in &self.volumes {
				let expected = manifest.expected(status, Some(name));
				let row = summary["volumes"]
					.as_array()
					.unwrap()
					.iter()
					.find(|row| row["volume_uuid"] == json!(uuid));
				let number = |field: &str| row.map_or(json!(0), |row| row[field].clone());
				assert_eq!(number(files), expected.files.len(), "{status} on {name}");
				assert_eq!(number(bytes), expected.bytes, "{status} bytes on {name}");
				let listed = self
					.listed(json!({ "redundancy": [status], "volumes": [uuid] }))
					.await?;
				assert_eq!(listed, expected.files, "{status} drill-down on {name}");
			}
		}

		// The older flag is the same two lists.
		for (at_risk, status) in [(true, "AtRisk"), (false, "Redundant")] {
			assert_eq!(
				self.listed(json!({ "at_risk": at_risk })).await?,
				manifest.expected(status, None).files
			);
		}

		// Every file and every byte is in one status, in the library and on each volume.
		let everything = manifest.group(|_| true);
		assert_eq!(totals["total_file_count"], everything.files.len());
		assert_eq!(
			self.listed(json!({ "redundancy": STATUSES })).await?,
			everything.files
		);
		let hashed = manifest.group(|copy| copy.content.is_some()).bytes;
		assert_eq!(totals["total_unique_content_bytes"], hashed);
		let score = manifest.expected("Redundant", None).bytes as f64 / everything.bytes as f64;
		assert!((totals["replication_score"].as_f64().unwrap() - score).abs() < 1e-9);
		for (name, disk, connected) in &self.disks {
			let expected = manifest.group(|copy| copy.volume == *name);
			let row = summary["volumes"]
				.as_array()
				.unwrap()
				.iter()
				.find(|row| row["volume_uuid"] == json!(self.volumes[name]))
				.unwrap_or_else(|| panic!("{name} holds files and is in the summary"));
			assert_eq!(row["total_file_count"], expected.files.len(), "{name}");
			assert_eq!(row["total_bytes"], expected.bytes, "{name}");
			assert_eq!(row["physical_disk"], json!(disk), "{name}");
			assert_eq!(row["is_online"], json!(connected), "{name}");
			// Without a status, the list also has the one folder that is on each volume.
			let stored = self
				.listed(json!({ "volumes": [self.volumes[name]] }))
				.await?;
			assert!(stored.is_superset(&expected.files), "{name}");
			assert_eq!(stored.len(), expected.files.len() + 1, "{name}");
		}
		Ok(summary)
	}
}

/// `files`: how many files each status must have, in the order of `STATUSES`.
fn assert_files(summary: &Value, volume: Option<Uuid>, files: [u32; 5]) {
	let row = match volume {
		None => &summary["library_totals"],
		Some(uuid) => summary["volumes"]
			.as_array()
			.unwrap()
			.iter()
			.find(|row| row["volume_uuid"] == json!(uuid))
			.unwrap(),
	};
	let counted = [
		"at_risk_file_count",
		"redundant_file_count",
		"offline_copy_file_count",
		"unknown_disk_file_count",
		"unhashed_file_count",
	]
	.map(|field| row[field].as_u64().unwrap() as u32);
	assert_eq!(counted, files, "{row}");
}

/// Two partitions of one disk, a USB disk, a card nobody can name and a hidden mount.
const DISKS: [Disk; 5] = [
	("system", Some("v2:sdisk-a"), true),
	("data", Some("v2:sdisk-a"), true),
	("usb", Some("v2:sdisk-b"), true),
	("card", None, true),
	("hidden", Some("v2:sdisk-c"), true),
];

const FILES: [(&str, &[(&str, &str)]); 5] = [
	(
		"system",
		&[
			("alone.txt", "only on the system partition"),
			("draft.txt", "two paths on one volume"),
			("draft copy.txt", "two paths on one volume"),
			("partitions.txt", "on both partitions of disk a"),
			("photo.txt", "on the system disk and the usb disk!"),
			("card.txt", "on the system disk and a card"),
			("everywhere.txt", "everywhere"),
			("empty.txt", ""),
			("new.txt", "not hashed yet"),
		],
	),
	(
		"data",
		&[
			("partitions.txt", "on both partitions of disk a"),
			("everywhere.txt", "everywhere"),
		],
	),
	(
		"usb",
		&[
			("photo.txt", "on the system disk and the usb disk!"),
			("usb only.txt", "one copy, on a disk that leaves the house"),
			("everywhere.txt", "everywhere"),
		],
	),
	(
		"card",
		&[
			("card.txt", "on the system disk and a card"),
			("everywhere.txt", "everywhere"),
		],
	),
	("hidden", &[("cache.txt", "one copy on a hidden mount")]),
];

async fn within<T>(test: impl std::future::Future<Output = Result<T>>) -> Result<T> {
	tokio::time::timeout(Duration::from_secs(180), test).await?
}

async fn harness(name: &str) -> Result<IndexingHarness> {
	IndexingHarnessBuilder::new(name)
		.disable_watcher()
		.build()
		.await
}

#[tokio::test]
async fn every_number_and_drill_down_agrees_with_the_files_on_disk() -> Result<()> {
	within(async {
		let harness = harness("redundancy_manifest").await?;
		let mut fixture = Fixture::new(&harness, DISKS.to_vec(), &FILES).await?;
		let db = fixture.db().clone();
		// A file that content identification has not reached.
		db.execute_unprepared("UPDATE entries SET content_id = NULL WHERE name = 'new'")
			.await?;

		// The numbers by hand: at risk are alone, draft twice, partitions twice, usb only and
		// cache. Redundant are photo twice and everywhere four times. The card hides its disk.
		let summary = fixture.check().await?;
		assert_files(&summary, None, [7, 6, 0, 2, 2]);
		assert_files(&summary, Some(fixture.volumes["system"]), [4, 2, 0, 1, 2]);
		assert_files(&summary, Some(fixture.volumes["data"]), [1, 1, 0, 0, 0]);
		assert_files(&summary, Some(fixture.volumes["hidden"]), [1, 0, 0, 0, 0]);
		assert_eq!(summary["library_totals"]["total_redundant_bytes"], 36 + 10);

		// The USB disk leaves: its copies stay on record and stop being proof.
		fixture.connect("usb", false).await?;
		let summary = fixture.check().await?;
		assert_files(&summary, None, [7, 0, 6, 2, 2]);
		assert_eq!(summary["library_totals"]["replication_score"], 0.0);

		fixture.connect("usb", true).await?;
		let summary = fixture.check().await?;
		assert_files(&summary, None, [7, 6, 0, 2, 2]);

		// A rename keeps the file, its UUID and every number.
		let id = |manifest: &Manifest, volume: &str, content: &str| {
			manifest
				.copies
				.iter()
				.find(|copy| copy.volume == volume && copy.content.as_deref() == Some(content))
				.map(|copy| copy.id)
		};
		let photo = "on the system disk and the usb disk!";
		let before = id(&fixture.manifest().await?, "system", photo).unwrap();
		fixture.locations["system"]
			.move_file("photo.txt", "holiday.txt")
			.await?;
		fixture.locations["system"].reindex().await?;
		fixture.place().await?;
		db.execute_unprepared("UPDATE entries SET content_id = NULL WHERE name = 'new'")
			.await?;
		let renamed = fixture.check().await?;
		assert_eq!(
			id(&fixture.manifest().await?, "system", photo),
			Some(before)
		);
		assert_files(&renamed, None, [7, 6, 0, 2, 2]);
		assert_eq!(renamed["library_totals"], summary["library_totals"]);

		// Without the USB copy, the photo is at risk: the usb disk loses one file, and the one on
		// the system disk moves from redundant to at risk.
		fixture.locations["usb"].delete_file("photo.txt").await?;
		fixture.locations["usb"].reindex().await?;
		fixture.place().await?;
		let summary = fixture.check().await?;
		assert_files(&summary, None, [8, 4, 0, 2, 2]);
		assert_eq!(fixture.manifest().await?.file(before).volume, "system");
		assert!(fixture
			.listed(json!({ "redundancy": ["AtRisk"] }))
			.await?
			.contains(&before));

		drop(fixture);
		harness.shutdown().await
	})
	.await
}

#[tokio::test]
async fn copy_counts_and_volume_filters_match_the_manifest() -> Result<()> {
	within(async {
		let harness = harness("redundancy_filters").await?;
		let mut fixture = Fixture::new(&harness, DISKS.to_vec(), &FILES).await?;
		fixture.connect("usb", false).await?;
		let manifest = fixture.manifest().await?;
		let copies = |copy: &Copy| copy.content.as_ref().map(|c| manifest.proven_copies(c));

		// "everywhere" is on four volumes and two known disks. A disconnected disk counts here.
		for count in 0..=4usize {
			let filter = |min: Option<usize>, max: Option<usize>| {
				fixture.listed(json!({ "min_volume_count": min, "max_volume_count": max }))
			};
			assert_eq!(
				filter(Some(count), Some(count)).await?,
				manifest.group(|copy| copies(copy) == Some(count)).files,
				"exactly {count}"
			);
			assert_eq!(
				filter(Some(count), None).await?,
				manifest
					.group(|copy| copies(copy).is_some_and(|n| n >= count))
					.files,
				"at least {count}"
			);
			assert_eq!(
				filter(None, Some(count)).await?,
				manifest
					.group(|copy| copies(copy).is_some_and(|n| n <= count))
					.files,
				"at most {count}"
			);
		}

		// What the comparison screen asks for each pair of volumes.
		let names: Vec<&str> = fixture.volumes.keys().copied().collect();
		for a in &names {
			for b in names.iter().filter(|b| *b != a) {
				let (id_a, id_b) = (fixture.volumes[a], fixture.volumes[b]);
				let on = |copy: &Copy, volume: &str| {
					copy.content
						.as_ref()
						.is_some_and(|c| manifest.volumes_with(c).contains(volume))
				};
				assert_eq!(
					fixture
						.listed(json!({ "volumes": [id_a], "not_on_volumes": [id_b] }))
						.await?,
					manifest
						.group(|copy| {
							copy.volume == *a && copy.content.is_some() && !on(copy, b)
						})
						.files,
					"unique to {a} against {b}"
				);
				assert_eq!(
					fixture
						.listed(json!({ "volumes": [id_a, id_b], "on_volumes": [id_a, id_b] }))
						.await?,
					manifest
						.group(|copy| {
							(copy.volume == *a || copy.volume == *b) && on(copy, a) && on(copy, b)
						})
						.files,
					"shared by {a} and {b}"
				);
			}
		}

		// Sorted lists keep their order across pages.
		for (direction, ascending) in [("Asc", true), ("Desc", false)] {
			let sizes: Vec<i64> = fixture
				.list(
					json!({ "redundancy": ["AtRisk", "UnknownDisk"] }),
					json!({ "field": "Size", "direction": direction }),
				)
				.await?
				.into_iter()
				.map(|id| manifest.file(id).size)
				.collect();
			assert!(sizes.len() > 6, "more than two pages");
			assert!(sizes.windows(2).all(|pair| if ascending {
				pair[0] <= pair[1]
			} else {
				pair[0] >= pair[1]
			}));
		}

		// The filter also applies to a text search, which takes another path to the entries.
		let found = fixture
			.rpc(
				"query:search.files",
				json!({
					"query": "everywhere", "scope": "Library", "mode": "Fast",
					"filters": { "redundancy": ["OfflineCopy"], "volumes": [fixture.volumes["data"]] },
					"sort": {"field": "Name", "direction": "Asc"},
					"pagination": {"limit": 10, "offset": 0},
				}),
			)
			.await?;
		assert_eq!(found["total_found"], 1, "{found}");

		drop(fixture);
		harness.shutdown().await
	})
	.await
}

#[tokio::test]
async fn scopes_and_removed_volumes_never_raise_the_redundant_total() -> Result<()> {
	within(async {
		let harness = harness("redundancy_scope").await?;
		let fixture = Fixture::new(&harness, DISKS.to_vec(), &FILES).await?;
		let whole = fixture.check().await?;
		let scoped = |names: &[&str]| {
			let ids: Vec<Uuid> = names.iter().map(|name| fixture.volumes[name]).collect();
			fixture.rpc("query:redundancy.summary", json!({ "volume_uuids": ids }))
		};

		// Content on both volumes of a scope counts once, and so does every other total.
		let manifest = fixture.manifest().await?;
		let scope = ["system", "data"];
		let summary = scoped(&scope).await?;
		let inside = manifest.group(|copy| scope.contains(&copy.volume.as_str()));
		let hashed =
			manifest.group(|copy| copy.content.is_some() && scope.contains(&copy.volume.as_str()));
		let totals = &summary["library_totals"];
		assert_eq!(totals["total_file_count"], inside.files.len());
		assert_eq!(totals["total_unique_content_bytes"], hashed.bytes);
		assert_eq!(totals["files_without_volume"], 0);
		let redundant = manifest
			.group(|copy| {
				manifest.status(copy) == "Redundant" && scope.contains(&copy.volume.as_str())
			})
			.bytes;
		assert_eq!(totals["total_redundant_bytes"], redundant);
		assert_eq!(summary["volumes"].as_array().unwrap().len(), 2);

		// The entries of a volume that leaves the library stay in the index. They are no copy,
		// and content that only they held must not turn into redundant bytes.
		volume::Entity::delete_many()
			.filter(volume::Column::Uuid.eq(fixture.volumes["usb"]))
			.exec(fixture.db())
			.await?;
		let removed = fixture.rpc("query:redundancy.summary", json!({})).await?;
		assert_eq!(removed["volumes"].as_array().unwrap().len(), 4);
		assert_eq!(removed["library_totals"]["files_without_volume"], 3);
		assert_eq!(
			removed["library_totals"]["total_file_count"]
				.as_u64()
				.unwrap()
				+ 3,
			whole["library_totals"]["total_file_count"]
				.as_u64()
				.unwrap()
		);
		assert_eq!(removed["library_totals"]["total_redundant_bytes"], 0);
		assert_eq!(removed["library_totals"]["redundant_file_count"], 0);
		let usb: BTreeSet<Uuid> = manifest.group(|copy| copy.volume == "usb").files;
		let every_status = fixture.listed(json!({ "redundancy": STATUSES })).await?;
		assert!(every_status.is_disjoint(&usb));
		assert_eq!(
			every_status.len() as u64,
			removed["library_totals"]["total_file_count"]
				.as_u64()
				.unwrap()
		);

		// The same applies to the files unique to a location: the copy is gone with its volume.
		let location = fixture.locations["system"].uuid;
		let unique = fixture
			.rpc(
				"query:files.unique_to_location",
				json!({ "location_id": location, "limit": null }),
			)
			.await?;
		let mut names: Vec<&str> = unique["unique_files"]
			.as_array()
			.unwrap()
			.iter()
			.map(|file| file["name"].as_str().unwrap())
			.collect();
		names.sort_unstable();
		assert_eq!(names, ["alone", "draft", "draft copy", "new", "photo"]);
		assert_eq!(unique["unhashed_count"], 1, "empty.txt has no hash");
		assert_eq!(unique["unhashed_size"], 0);

		// A library without volumes still answers.
		volume::Entity::delete_many().exec(fixture.db()).await?;
		let empty = fixture.rpc("query:redundancy.summary", json!({})).await?;
		assert_eq!(empty["volumes"], json!([]));
		assert_eq!(empty["library_totals"]["total_file_count"], 0);
		assert!(fixture.listed(json!({ "at_risk": true })).await?.is_empty());

		drop(fixture);
		harness.shutdown().await
	})
	.await
}

#[tokio::test]
async fn a_synchronized_catalog_only_counts_a_second_device_that_can_be_reached() -> Result<()> {
	within(async {
		let harness = TwoDeviceHarnessBuilder::new("redundancy_two_devices")
			.await?
			.build()
			.await?;
		let (alice, bob) = (harness.device_alice_id, harness.device_bob_id);
		let folders = tempfile::TempDir::new()?;
		for (name, files) in [
			("alice", ["both devices", "alice alone"].as_slice()),
			("bob", ["both devices", "bob"].as_slice()),
		] {
			let folder = folders.path().join(name);
			std::fs::create_dir(&folder)?;
			for (index, contents) in files.iter().enumerate() {
				std::fs::write(folder.join(format!("{index}.txt")), contents)?;
			}
		}
		let folder = |name: &str| folders.path().join(name).to_string_lossy().into_owned();
		harness
			.add_and_index_location_alice(&folder("alice"), "alice")
			.await?;
		harness
			.add_and_index_location_bob(&folder("bob"), "bob")
			.await?;
		harness.wait_for_sync(Duration::from_secs(60)).await?;

		// The numbers below are Bob's, whose core shares this process with Alice's.
		wing_core::device::set_current_device_id(bob);
		let db = harness.library_bob.db().conn();
		let summary = async || {
			RpcServer::execute_json_operation(
				"query:redundancy.summary",
				Some(harness.library_bob.id()),
				json!({}),
				&harness.core_bob,
			)
			.await
			.map_err(anyhow::Error::msg)
		};
		// The owner of a volume names its disk, and the name reaches the other device.
		let publish = async |owner: Uuid, disk: Option<&str>| -> Result<()> {
			let library = if owner == alice {
				&harness.library_alice
			} else {
				&harness.library_bob
			};
			for row in volume::Entity::find()
				.filter(volume::Column::DeviceId.eq(owner))
				.all(library.db().conn())
				.await?
			{
				let mut row: volume::ActiveModel = row.into();
				row.physical_disk = Set(disk.map(Into::into));
				row.is_removable = Set(Some(false));
				row.is_online = Set(true);
				let row = row.update(library.db().conn()).await?;
				library.sync_model(&row, ChangeType::Update).await?;
			}
			loop {
				let rows = volume::Entity::find()
					.filter(volume::Column::DeviceId.eq(owner))
					.all(db)
					.await?;
				if rows.iter().all(|row| row.physical_disk.as_deref() == disk) {
					return Ok(());
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		};

		// Neither owner knows its disk: two volumes with the same content prove nothing.
		publish(alice, None).await?;
		publish(bob, None).await?;
		wing_core::device::set_device_connected(alice, true);
		assert_files(&summary().await?, None, [2, 0, 0, 2, 0]);

		// Each names its disk, but Alice's computer is off.
		publish(alice, Some("v2:sdisk-alice")).await?;
		publish(bob, Some("v2:sdisk-bob")).await?;
		wing_core::device::set_device_connected(alice, false);
		let offline = summary().await?;
		assert_files(&offline, None, [2, 0, 2, 0, 0]);
		assert_eq!(offline["library_totals"]["replication_score"], 0.0);

		wing_core::device::set_device_connected(alice, true);
		let connected = summary().await?;
		assert_files(&connected, None, [2, 2, 0, 0, 0]);
		assert_eq!(connected["library_totals"]["total_redundant_bytes"], 12);

		// One disk that both computers indexed is one copy.
		publish(alice, Some("v2:sdisk-bob")).await?;
		assert_files(&summary().await?, None, [4, 0, 0, 0, 0]);

		// A peer on an older version does not send the disk, so it is unknown again.
		let row = volume::Entity::find()
			.filter(volume::Column::DeviceId.eq(alice))
			.one(db)
			.await?
			.unwrap();
		let mut payload = row.to_sync_json()?;
		assert_eq!(payload["physical_disk"], "v2:sdisk-bob");
		payload.as_object_mut().unwrap().remove("physical_disk");
		volume::Model::apply_state_change(payload, db).await?;
		assert_files(&summary().await?, None, [2, 0, 0, 2, 0]);

		wing_core::device::set_device_connected(alice, false);
		Ok(())
	})
	.await
}
