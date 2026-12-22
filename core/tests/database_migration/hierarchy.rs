//! Closure-table queries over a small entry tree.

use sea_orm::{ActiveModelTrait, DatabaseConnection, Set};
use tempfile::TempDir;

use wing_core::{
	infra::db::entities::{entry, entry_closure},
	ops::indexing::HierarchyQuery,
};

use super::create_library;

async fn insert(
	db: &DatabaseConnection,
	id: i32,
	name: &str,
	parent: Option<i32>,
	size: i64,
) -> entry::Model {
	let at = wing_core::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
	entry::ActiveModel {
		id: Set(id),
		uuid: Set(Some(uuid::Uuid::from_u128(id as u128))),
		name: Set(name.to_owned()),
		kind: Set(if size == 0 { 1 } else { 0 }),
		size: Set(size),
		aggregate_size: Set(0),
		child_count: Set(0),
		file_count: Set(0),
		parent_id: Set(parent),
		created_at: Set(at),
		modified_at: Set(at),
		..Default::default()
	}
	.insert(db)
	.await
	.unwrap()
}

async fn link(db: &DatabaseConnection, ancestor: i32, descendant: i32, depth: i32) {
	entry_closure::ActiveModel {
		ancestor_id: Set(ancestor),
		descendant_id: Set(descendant),
		depth: Set(depth),
	}
	.insert(db)
	.await
	.unwrap();
}

/// Builds this tree, where `moved` (id 2) was created before its new parent
/// `late` (id 3) and then moved under it:
///
/// ```text
/// root (1)
/// ├── late (3)
/// │   └── moved (2)
/// │       ├── b.txt (5, 20 bytes)
/// │       └── a.txt (4, 10 bytes)
/// └── other (6)
///     └── c.txt (7, 5 bytes)
/// ```
async fn tree(db: &DatabaseConnection) {
	insert(db, 1, "root", None, 0).await;
	insert(db, 3, "late", Some(1), 0).await;
	insert(db, 2, "moved", Some(3), 0).await;
	insert(db, 4, "a.txt", Some(2), 10).await;
	insert(db, 5, "b.txt", Some(2), 20).await;
	insert(db, 6, "other", Some(1), 0).await;
	insert(db, 7, "c.txt", Some(6), 5).await;
	let ancestry: &[(i32, &[i32])] = &[
		(1, &[]),
		(3, &[1]),
		(2, &[3, 1]),
		(4, &[2, 3, 1]),
		(5, &[2, 3, 1]),
		(6, &[1]),
		(7, &[6, 1]),
	];
	for (entry, ancestors) in ancestry {
		link(db, *entry, *entry, 0).await;
		for (depth, ancestor) in ancestors.iter().enumerate() {
			link(db, *ancestor, *entry, depth as i32 + 1).await;
		}
	}
}

fn ids(entries: &[entry::Model]) -> Vec<i32> {
	entries.iter().map(|e| e.id).collect()
}

#[tokio::test]
async fn closure_queries_walk_the_tree_without_recursion() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = db.conn();
	tree(conn).await;

	// Direct children come back sorted by name.
	assert_eq!(
		ids(&HierarchyQuery::get_children(conn, 1).await.unwrap()),
		vec![3, 6]
	);
	assert_eq!(
		ids(&HierarchyQuery::get_children(conn, 2).await.unwrap()),
		vec![4, 5]
	);
	assert!(HierarchyQuery::get_children(conn, 4)
		.await
		.unwrap()
		.is_empty());

	let mut below_root = ids(&HierarchyQuery::get_descendants(conn, 1).await.unwrap());
	below_root.sort();
	assert_eq!(below_root, vec![2, 3, 4, 5, 6, 7]);
	assert!(HierarchyQuery::get_descendants(conn, 7)
		.await
		.unwrap()
		.is_empty());
	assert_eq!(HierarchyQuery::count_descendants(conn, 1).await.unwrap(), 6);
	assert_eq!(HierarchyQuery::count_descendants(conn, 2).await.unwrap(), 2);
	assert_eq!(HierarchyQuery::get_subtree_size(conn, 1).await.unwrap(), 35);
	assert_eq!(HierarchyQuery::get_subtree_size(conn, 2).await.unwrap(), 30);
	assert_eq!(HierarchyQuery::get_subtree_size(conn, 4).await.unwrap(), 0);

	assert_eq!(
		ids(&HierarchyQuery::get_at_depth(conn, 1, 2).await.unwrap()),
		vec![7, 2]
	);
	assert_eq!(
		ids(&HierarchyQuery::get_at_depth(conn, 1, 3).await.unwrap()),
		vec![4, 5]
	);
	assert!(HierarchyQuery::get_at_depth(conn, 1, 9)
		.await
		.unwrap()
		.is_empty());

	assert!(HierarchyQuery::is_ancestor_of(conn, 1, 5).await.unwrap());
	assert!(HierarchyQuery::is_ancestor_of(conn, 3, 4).await.unwrap());
	assert!(!HierarchyQuery::is_ancestor_of(conn, 6, 4).await.unwrap());
	// An entry is not its own ancestor.
	assert!(!HierarchyQuery::is_ancestor_of(conn, 2, 2).await.unwrap());
	assert!(HierarchyQuery::get_ancestors(conn, 1)
		.await
		.unwrap()
		.is_empty());
}

#[tokio::test]
async fn ancestors_follow_the_tree_even_when_a_parent_is_newer_than_its_child() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = db.conn();
	tree(conn).await;

	// Root first, nearest parent last, whatever order the rows were created in.
	assert_eq!(
		ids(&HierarchyQuery::get_ancestors(conn, 4).await.unwrap()),
		vec![1, 3, 2]
	);

	// The lowest common ancestor of the two files is the folder that holds them.
	let common = HierarchyQuery::find_common_ancestor(conn, 4, 5)
		.await
		.unwrap()
		.unwrap();
	assert_eq!(common.name, "moved");
	let common = HierarchyQuery::find_common_ancestor(conn, 4, 7)
		.await
		.unwrap()
		.unwrap();
	assert_eq!(common.name, "root");
	assert!(HierarchyQuery::find_common_ancestor(conn, 1, 4)
		.await
		.unwrap()
		.is_none());
}
