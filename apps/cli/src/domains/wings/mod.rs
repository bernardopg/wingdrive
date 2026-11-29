use crate::{context::Context, util::prelude::*};
use anyhow::Result;
use clap::Subcommand;
use comfy_table::{presets::UTF8_BORDERS_ONLY, Cell, Table};
use wing_core::ops::wings::{
	get_layout::output::WingLayoutOutput, WingLayoutQueryInput, WingsListOutput,
	WingsListQueryInput,
};

#[derive(Debug, Clone, Subcommand)]
pub enum WingsCmd {
	/// List all wings
	List,
	/// Get a wing's layout
	Layout {
		/// Wing ID
		wing_id: String,
	},
}

pub async fn exec(cmd: WingsCmd, ctx: &Context) -> Result<()> {
	match cmd {
		WingsCmd::List => list_wings(ctx).await,
		WingsCmd::Layout { wing_id } => get_layout(ctx, wing_id).await,
	}
}

async fn list_wings(ctx: &Context) -> Result<()> {
	ctx.require_current_library()?;
	let result: WingsListOutput = execute_query!(ctx, WingsListQueryInput);

	print_output!(ctx, &result, |result: &WingsListOutput| {
		if result.wings.is_empty() {
			println!("No wings in this library.");
			return;
		}
		let mut table = Table::new();
		table.load_style(UTF8_BORDERS_ONLY);
		table.set_header(vec!["ID", "Name", "Icon", "Color", "Order"]);
		for wing in &result.wings {
			table.add_row(vec![
				Cell::new(wing.id),
				Cell::new(&wing.name),
				Cell::new(&wing.icon),
				Cell::new(&wing.color),
				Cell::new(wing.order),
			]);
		}
		println!("{table}");
	});

	Ok(())
}

async fn get_layout(ctx: &Context, wing_id: String) -> Result<()> {
	ctx.require_current_library()?;
	let wing_id = uuid::Uuid::parse_str(&wing_id)
		.map_err(|e| anyhow::anyhow!("Invalid wing ID {wing_id:?}: {e}"))?;
	let layout: WingLayoutOutput = execute_query!(ctx, WingLayoutQueryInput { wing_id });

	print_output!(ctx, &layout, |layout: &WingLayoutOutput| {
		println!("{} ({})", layout.wing.name, layout.id);
		for item in &layout.wing_items {
			println!("  - {:?}", item.item_type);
		}
		for group in &layout.groups {
			println!("  {} ({:?})", group.group.name, group.group.group_type);
			for item in &group.items {
				println!("    - {:?}", item.item_type);
			}
		}
	});

	Ok(())
}
