mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::context::Context;
use crate::util::prelude::*;

use wing_core::domain::tag::Tag;
use wing_core::ops::tags::{
	ancestors::{GetTagAncestorsInput, GetTagAncestorsOutput},
	apply::output::ApplyTagsOutput,
	by_id::{GetTagByIdInput, GetTagByIdOutput},
	children::{GetTagChildrenInput, GetTagChildrenOutput},
	create::output::CreateTagOutput,
	files_by_tag::{GetFilesByTagInput, GetFilesByTagOutput},
	search::output::SearchTagsOutput,
	search::query::SearchTagsQuery,
	DeleteTagInput, DeleteTagOutput, UnapplyTagsInput, UnapplyTagsOutput,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum TagCmd {
	/// Create a new tag
	Create(TagCreateArgs),
	/// Apply one or more tags to entries
	Apply(TagApplyArgs),
	/// Search for tags
	Search(TagSearchArgs),
	/// Remove tags from files
	Untag(TagUntagArgs),
	/// Show one tag
	Show { tag_id: uuid::Uuid },
	/// List a tag's direct children
	Children { tag_id: uuid::Uuid },
	/// List a tag's parents, up to the root
	Ancestors { tag_id: uuid::Uuid },
	/// List files that carry a tag
	Files(TagFilesArgs),
	/// Delete a tag and remove it from every file
	Delete(TagDeleteArgs),
}

pub async fn run(ctx: &Context, cmd: TagCmd) -> Result<()> {
	match cmd {
		TagCmd::Create(args) => {
			let input: wing_core::ops::tags::create::input::CreateTagInput = args.into();
			let out: CreateTagOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &CreateTagOutput| {
				println!("{} (id: {})", o.canonical_name, o.tag_id);
			});
		}
		TagCmd::Apply(args) => {
			let input: wing_core::ops::tags::apply::input::ApplyTagsInput = args.into();
			let out: ApplyTagsOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &ApplyTagsOutput| {
				println!(
					"Applied {} tag(s) to {} entries",
					o.tags_applied, o.entries_affected
				);
			});
		}
		TagCmd::Search(args) => {
			let input: wing_core::ops::tags::search::input::SearchTagsInput = args.into();
			let out: SearchTagsOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |o: &SearchTagsOutput| {
				if o.tags.is_empty() {
					println!("No tags found");
					return;
				}
				for r in &o.tags {
					println!("{} {}", r.tag.id, r.tag.canonical_name);
				}
			});
		}
		TagCmd::Untag(args) => {
			let out: UnapplyTagsOutput = execute_action!(ctx, UnapplyTagsInput::from(args));
			print_output!(ctx, &out, |o: &UnapplyTagsOutput| {
				println!(
					"Removed {} tag(s) from {} file(s)",
					o.tags_removed, o.entries_affected
				);
				for warning in &o.warnings {
					println!("Warning: {warning}");
				}
			});
		}
		TagCmd::Show { tag_id } => {
			let out: GetTagByIdOutput = execute_query!(ctx, GetTagByIdInput { tag_id });
			print_output!(ctx, &out, |o: &GetTagByIdOutput| match &o.tag {
				Some(tag) => print_tag_detail(tag),
				None => println!("No tag {tag_id}"),
			});
		}
		TagCmd::Children { tag_id } => {
			let out: GetTagChildrenOutput = execute_query!(ctx, GetTagChildrenInput { tag_id });
			print_output!(ctx, &out, |o: &GetTagChildrenOutput| print_tags(
				&o.children
			));
		}
		TagCmd::Ancestors { tag_id } => {
			let out: GetTagAncestorsOutput = execute_query!(ctx, GetTagAncestorsInput { tag_id });
			print_output!(ctx, &out, |o: &GetTagAncestorsOutput| print_tags(
				&o.ancestors
			));
		}
		TagCmd::Files(args) => {
			let out: GetFilesByTagOutput = execute_query!(ctx, GetFilesByTagInput::from(args));
			print_output!(ctx, &out, |o: &GetFilesByTagOutput| {
				if o.files.is_empty() {
					println!("No files carry this tag");
				}
				for file in &o.files {
					println!("{} {}", file.id, file.wing_path);
				}
			});
		}
		TagCmd::Delete(args) => {
			confirm_or_abort(
				&format!(
					"This deletes tag {} and removes it from every file. Continue?",
					args.tag_id
				),
				args.yes,
			)?;
			let out: DeleteTagOutput = execute_action!(
				ctx,
				DeleteTagInput {
					tag_id: args.tag_id
				}
			);
			print_output!(ctx, &out, |o: &DeleteTagOutput| {
				println!(
					"{}",
					if o.deleted {
						"Tag deleted"
					} else {
						"No such tag"
					}
				);
			});
		}
	}
	Ok(())
}

fn print_tags(tags: &[Tag]) {
	if tags.is_empty() {
		println!("No tags");
	}
	for tag in tags {
		println!("{} {}", tag.id, tag.canonical_name);
	}
}

fn print_tag_detail(tag: &Tag) {
	println!("{} ({})", tag.canonical_name, tag.id);
	if let Some(namespace) = &tag.namespace {
		println!("Namespace: {namespace}");
	}
	if let Some(display) = &tag.display_name {
		println!("Display name: {display}");
	}
	if !tag.aliases.is_empty() {
		println!("Aliases: {}", tag.aliases.join(", "));
	}
	if let Some(description) = &tag.description {
		println!("Description: {description}");
	}
	println!("Type: {}", tag.tag_type.as_str());
}
