//! `wing adapter`: tools for writing an adapter. They run locally and need no daemon.
//!
//! `init` copies a template of the registry into a new folder. `test` runs the contract harness,
//! which lives in `wing-archive`. `validate` runs the review checks Wingbot posts on a registry pull
//! request. `pack` writes an archive and an index entry into a folder that, once signed, serves as
//! an extra registry. Those checks are Python (`tools/wingreg` in
//! bernardopg/wingdrive-adapters) and parse adapter code with Python's own `ast`, so the CLI runs
//! them from a copy of the registry instead of keeping a Rust port that would drift from what the
//! review enforces.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use tokio::process::Command;

use wing_archive::harness;

const REGISTRY_URL: &str = "https://github.com/bernardopg/wingdrive-adapters";

#[derive(Subcommand, Debug)]
pub enum AdapterCmd {
	/// Create a new adapter folder from the registry's template
	Init(InitArgs),
	/// Pack an adapter into a registry folder: archive, icon and index.json entry
	Pack(PackArgs),
	/// Run an adapter against its fixtures/<case> folders, as the daemon and the registry do
	Test(TestArgs),
	/// Run the registry's review checks on an adapter folder, as Wingbot does on a pull request
	Validate(ValidateArgs),
}

#[derive(Args, Debug)]
pub struct InitArgs {
	/// Folder to create; its name becomes the adapter id (lowercase letters, digits and dashes)
	pub dir: PathBuf,
	/// Template language
	#[arg(long, value_enum, default_value_t = TemplateLang::Python)]
	pub lang: TemplateLang,
	/// Display name; defaults to the id with spaces
	#[arg(long)]
	pub name: Option<String>,
	/// A checkout of bernardopg/wingdrive-adapters to copy the template from. Without it, the
	/// cached copy that `validate` uses
	#[arg(long)]
	pub registry: Option<PathBuf>,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateLang {
	Python,
	Rust,
}

#[derive(Args, Debug)]
pub struct PackArgs {
	/// Adapter folder, the one that holds adapter.toml
	#[arg(default_value = ".")]
	pub dir: PathBuf,
	/// Registry folder to write `<id>-<version>.tar.gz`, the icon and index.json into
	#[arg(long, short = 'o')]
	pub out: PathBuf,
}

#[derive(Args, Debug)]
pub struct TestArgs {
	/// Adapter folder, the one that holds adapter.toml
	#[arg(default_value = ".")]
	pub dir: PathBuf,
	/// Run only this case
	#[arg(long)]
	pub case: Option<String>,
}

#[derive(Args, Debug)]
pub struct ValidateArgs {
	/// Adapter folder, the one that holds adapter.toml
	#[arg(default_value = ".")]
	pub dir: PathBuf,
	/// A checkout of bernardopg/wingdrive-adapters to take the checks from. Without it, a copy in
	/// the cache folder is cloned on first use and updated on each run. WINGDRIVE_ADAPTER_REGISTRY
	/// sets the same
	#[arg(long)]
	pub registry: Option<PathBuf>,
	/// Only the static checks: skip the adapter's tests and the contract harness
	#[arg(long = "static")]
	pub static_only: bool,
}

pub async fn run(cmd: AdapterCmd) -> Result<()> {
	match cmd {
		AdapterCmd::Init(args) => init(&args).await,
		AdapterCmd::Pack(args) => pack(&args),
		AdapterCmd::Test(args) => test(&args).await,
		AdapterCmd::Validate(args) => validate(&args).await,
	}
}

/// Template id in `templates/python/adapter.toml`, replaced by the new adapter's id.
const TEMPLATE_ID: &str = "text-notes";
/// Template display name, replaced by the new adapter's name.
const TEMPLATE_NAME: &str = "Text notes";

/// Whether `id` is a valid registry adapter id: 3 to 40 lowercase letters, digits and dashes,
/// starting with a letter and ending with a letter or digit (`schema/adapter.schema.json`).
fn valid_id(id: &str) -> bool {
	let bytes = id.as_bytes();
	(3..=40).contains(&bytes.len())
		&& bytes[0].is_ascii_lowercase()
		&& bytes[bytes.len() - 1].is_ascii_alphanumeric()
		&& bytes
			.iter()
			.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// `my-notes` as `My notes`.
fn name_from_id(id: &str) -> String {
	let words = id.replace('-', " ");
	let mut chars = words.chars();
	match chars.next() {
		Some(first) => first.to_uppercase().chain(chars).collect(),
		None => String::new(),
	}
}

async fn init(args: &InitArgs) -> Result<()> {
	let id = args
		.dir
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or_default()
		.to_string();
	if !valid_id(&id) {
		bail!(
			"{id:?} cannot be an adapter id: use 3 to 40 lowercase letters, digits and dashes, \
			 starting with a letter"
		);
	}
	if args.dir.exists()
		&& std::fs::read_dir(&args.dir)
			.map(|mut d| d.next().is_some())
			.unwrap_or(true)
	{
		bail!("{} already exists and is not empty", args.dir.display());
	}
	let registry = match args
		.registry
		.clone()
		.or_else(|| std::env::var_os("WINGDRIVE_ADAPTER_REGISTRY").map(PathBuf::from))
	{
		Some(path) => path,
		None => cached_registry().await?,
	};
	let folder = match args.lang {
		TemplateLang::Python => "python",
		TemplateLang::Rust => "rust",
	};
	let template = registry.join("templates").join(folder);
	if !template.join("adapter.toml").is_file() {
		bail!(
			"{} is not a checkout of {REGISTRY_URL} (templates/{folder} is missing)",
			registry.display()
		);
	}
	let name = args.name.clone().unwrap_or_else(|| name_from_id(&id));
	create_from_template(&template, &args.dir, &id, &name)?;
	println!("Created {} ({id}) in {}", name, args.dir.display());
	match args.lang {
		TemplateLang::Python => println!(
			"Next: edit adapter.toml and sync.py, then run `wing adapter test` and `wing adapter validate` there."
		),
		TemplateLang::Rust => {
			println!(
				"Next: edit adapter.toml and src/main.rs, build with `cargo build --release`, copy the \
				 program to bin/ and run `wing adapter test` there (see README.md)."
			);
			println!(
				"The registry does not publish compiled adapters yet, so `wing adapter validate` \
				 refuses them until it does."
			);
		}
	}
	Ok(())
}

/// Copies `template` into `dir` and renames the adapter to `id` and `name` in its manifest and
/// READMEs. Caches and the template's own git data are left behind.
fn create_from_template(template: &Path, dir: &Path, id: &str, name: &str) -> Result<()> {
	copy_template(template, dir)?;
	let manifest = dir.join("adapter.toml");
	let text = std::fs::read_to_string(&manifest)?;
	let text = text
		.replace(
			&format!("id = \"{TEMPLATE_ID}\""),
			&format!("id = \"{id}\""),
		)
		.replace(
			&format!("name = \"{TEMPLATE_NAME}\""),
			&format!("name = \"{name}\""),
		)
		.replace(
			&format!("wingdrive-adapter-{TEMPLATE_ID}"),
			&format!("wingdrive-adapter-{id}"),
		);
	std::fs::write(
		&manifest,
		text.replace(&format!("bin/{TEMPLATE_ID}"), &format!("bin/{id}")),
	)?;
	// The Rust template names its package and program after the id too.
	for file in [
		"Cargo.toml",
		"Cargo.lock",
		".github/workflows/test.yml",
		"tests/sync.rs",
	] {
		let path = dir.join(file);
		if let Ok(text) = std::fs::read_to_string(&path) {
			let text = text
				.replace(
					&format!("name = \"{TEMPLATE_ID}\""),
					&format!("name = \"{id}\""),
				)
				.replace(&format!("release/{TEMPLATE_ID}"), &format!("release/{id}"))
				.replace(
					&format!("CARGO_BIN_EXE_{TEMPLATE_ID}"),
					&format!("CARGO_BIN_EXE_{id}"),
				);
			std::fs::write(&path, text)?;
		}
	}
	for readme in ["README.md", "README.pt.md"] {
		let path = dir.join(readme);
		if let Ok(text) = std::fs::read_to_string(&path) {
			std::fs::write(
				&path,
				text.replacen(&format!("# {TEMPLATE_NAME}"), &format!("# {name}"), 1),
			)?;
		}
	}
	Ok(())
}

fn copy_template(from: &Path, to: &Path) -> Result<()> {
	std::fs::create_dir_all(to)?;
	for entry in std::fs::read_dir(from)? {
		let entry = entry?;
		let name = entry.file_name();
		if matches!(
			name.to_str(),
			Some("__pycache__" | ".pytest_cache" | ".git" | "target" | "bin")
		) {
			continue;
		}
		let target = to.join(&name);
		let kind = entry.file_type()?;
		if kind.is_dir() {
			copy_template(&entry.path(), &target)?;
		} else if kind.is_file() {
			std::fs::copy(entry.path(), &target)?;
		}
	}
	Ok(())
}

fn pack(args: &PackArgs) -> Result<()> {
	let dir = std::fs::canonicalize(&args.dir)
		.with_context(|| format!("{} is not a folder", args.dir.display()))?;
	let packed = wing_archive::store::pack::pack_adapter(&dir)?;
	std::fs::create_dir_all(&args.out)
		.with_context(|| format!("cannot create {}", args.out.display()))?;
	std::fs::write(args.out.join(packed.archive_name()), &packed.archive)?;
	if let Some(icon) = &packed.icon {
		std::fs::write(args.out.join(packed.icon_name()), icon)?;
	}
	let index = args.out.join("index.json");
	let sequence = wing_archive::store::pack::upsert_index_entry(
		&index,
		packed.index_entry(&dir.to_string_lossy()),
		"local",
	)?;
	let meta = &packed.manifest.adapter;
	println!(
		"Packed {} {} into {} (index {sequence})",
		meta.id,
		meta.version,
		args.out.display()
	);
	println!("Sign the index, then add the folder as a registry:");
	println!(
		"  minisign -S -s <secret key> -m {} -t \"wingdrive-adapters index {sequence}\"",
		index.display()
	);
	println!("  wing adapters registry add <name> <URL of index.json> --key @<public key>");
	Ok(())
}

async fn test(args: &TestArgs) -> Result<()> {
	let reports = harness::test_cases(&args.dir, args.case.as_deref()).await?;
	print!("{}", harness::format_reports(&reports));
	let failed = reports.iter().filter(|report| !report.passed()).count();
	if failed > 0 {
		bail!("{failed} of {} cases failed", reports.len());
	}
	Ok(())
}

async fn validate(args: &ValidateArgs) -> Result<()> {
	let dir = std::fs::canonicalize(&args.dir)
		.with_context(|| format!("{} is not a folder", args.dir.display()))?;
	if !dir.join("adapter.toml").is_file() {
		bail!("{} has no adapter.toml", dir.display());
	}
	let registry = match args
		.registry
		.clone()
		.or_else(|| std::env::var_os("WINGDRIVE_ADAPTER_REGISTRY").map(PathBuf::from))
	{
		Some(path) => path,
		None => cached_registry().await?,
	};
	let tools = registry.join("tools");
	if !tools.join("wingreg").join("__main__.py").is_file() {
		bail!(
			"{} is not a checkout of {REGISTRY_URL} (tools/wingreg is missing)",
			registry.display()
		);
	}

	let mut command = python_command().await?;
	command.args(["-m", "wingreg", "check"]).arg(&dir);
	if !args.static_only {
		command.arg("--run-code");
	}
	// The harness is this same binary, so the checks run against the contract this CLI speaks.
	if let Ok(exe) = std::env::current_exe() {
		command.env("WING_ADAPTER_TEST", exe);
	}
	let status = command
		.current_dir(&tools)
		.status()
		.await
		.context("could not start the registry checks")?;
	if !status.success() {
		bail!("the adapter does not pass the registry checks");
	}
	Ok(())
}

/// The registry copy in the cache folder, cloned or brought up to date with `main`.
///
/// Offline, an existing copy is used as it is, with a warning; without one there is nothing to
/// check against, so that is an error.
async fn cached_registry() -> Result<PathBuf> {
	let root = dirs::cache_dir()
		.context("no cache folder on this system; pass --registry")?
		.join("wingdrive")
		.join("adapter-registry");
	if root.join(".git").is_dir() {
		let fetched = git(
			&root,
			&["fetch", "--quiet", "--depth", "1", "origin", "main"],
		)
		.await;
		match fetched {
			Ok(()) => git(&root, &["reset", "--quiet", "--hard", "FETCH_HEAD"]).await?,
			Err(error) => eprintln!(
				"Could not update the registry checks ({error}); using the copy in {}",
				root.display()
			),
		}
		return Ok(root);
	}
	if let Some(parent) = root.parent() {
		std::fs::create_dir_all(parent)?;
	}
	let target = root.to_string_lossy().into_owned();
	git(
		Path::new("."),
		&["clone", "--quiet", "--depth", "1", REGISTRY_URL, &target],
	)
	.await
	.context("could not clone the registry; pass --registry with a local checkout")?;
	Ok(root)
}

async fn git(dir: &Path, args: &[&str]) -> Result<()> {
	let status = Command::new("git")
		.args(args)
		.current_dir(dir)
		.status()
		.await
		.context("git is not installed")?;
	if !status.success() {
		bail!("git {} failed", args.first().copied().unwrap_or_default());
	}
	Ok(())
}

/// A Python that can run the checks: `WINGDRIVE_ADAPTER_PYTHON` when set, else `uv` with Python
/// 3.12 and jsonschema, else a Python 3.11+ that already has jsonschema (the checks use `tomllib`
/// and `sys.stdlib_module_names`).
async fn python_command() -> Result<Command> {
	if let Some(python) = std::env::var_os("WINGDRIVE_ADAPTER_PYTHON") {
		return Ok(Command::new(python));
	}
	if found(Command::new("uv").arg("--version")).await {
		let mut command = Command::new("uv");
		command.args([
			"run",
			"--quiet",
			"--python",
			"3.12",
			"--with",
			"jsonschema",
			"python",
		]);
		return Ok(command);
	}
	let probe = "import sys, jsonschema; sys.exit(sys.version_info < (3, 11))";
	for python in ["python3", "python"] {
		if found(Command::new(python).args(["-c", probe])).await {
			return Ok(Command::new(python));
		}
	}
	bail!(
		"the registry checks need uv (https://docs.astral.sh/uv/) or Python 3.11+ with jsonschema \
		 (pip install jsonschema)"
	)
}

async fn found(command: &mut Command) -> bool {
	command
		.stdout(std::process::Stdio::null())
		.stderr(std::process::Stdio::null())
		.status()
		.await
		.map(|status| status.success())
		.unwrap_or(false)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn fixture_adapter() -> PathBuf {
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("../../crates/archive/tests/fixtures/harness/notes")
	}

	/// Copies a folder tree, so a test can change the copy.
	fn copy_tree(from: &Path, to: &Path) {
		std::fs::create_dir_all(to).unwrap();
		for entry in std::fs::read_dir(from).unwrap() {
			let path = entry.unwrap().path();
			let target = to.join(path.file_name().unwrap());
			if path.is_dir() {
				copy_tree(&path, &target);
			} else {
				std::fs::copy(&path, &target).unwrap();
			}
		}
	}

	fn validate_args(dir: &Path, registry: Option<&Path>, static_only: bool) -> AdapterCmd {
		AdapterCmd::Validate(ValidateArgs {
			dir: dir.to_path_buf(),
			registry: registry.map(Path::to_path_buf),
			static_only,
		})
	}

	// The fixture adapter is a Python script, as in the wing-archive harness tests.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn test_runs_every_case_or_the_one_named() {
		let all = AdapterCmd::Test(TestArgs {
			dir: fixture_adapter(),
			case: None,
		});
		run(all).await.unwrap();

		let one = AdapterCmd::Test(TestArgs {
			dir: fixture_adapter(),
			case: Some("two-notes".into()),
		});
		run(one).await.unwrap();

		let missing = AdapterCmd::Test(TestArgs {
			dir: fixture_adapter(),
			case: Some("no-such-case".into()),
		});
		assert!(run(missing).await.is_err());
	}

	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn test_fails_when_a_case_expects_other_records() {
		let tmp = tempfile::tempdir().unwrap();
		let adapter = tmp.path().join("notes");
		copy_tree(&fixture_adapter(), &adapter);
		let expected = adapter.join("fixtures/two-notes/expected.json");
		let text = std::fs::read_to_string(&expected).unwrap();
		std::fs::write(&expected, text.replace("\"words\": 4", "\"words\": 5")).unwrap();

		let error = run(AdapterCmd::Test(TestArgs {
			dir: adapter,
			case: None,
		}))
		.await
		.unwrap_err()
		.to_string();
		assert_eq!(error, "1 of 2 cases failed");
	}

	#[tokio::test]
	async fn validate_refuses_a_missing_folder_and_a_folder_without_manifest() {
		let tmp = tempfile::tempdir().unwrap();
		let gone = tmp.path().join("gone");
		let error = run(validate_args(&gone, Some(tmp.path()), true))
			.await
			.unwrap_err()
			.to_string();
		assert!(error.contains("is not a folder"), "{error}");

		let error = run(validate_args(tmp.path(), Some(tmp.path()), true))
			.await
			.unwrap_err()
			.to_string();
		assert!(error.ends_with("has no adapter.toml"), "{error}");
	}

	#[tokio::test]
	async fn validate_refuses_a_registry_without_the_checks() {
		let registry = tempfile::tempdir().unwrap();
		let error = run(validate_args(
			&fixture_adapter(),
			Some(registry.path()),
			true,
		))
		.await
		.unwrap_err()
		.to_string();
		assert!(error.contains("tools/wingreg is missing"), "{error}");
		assert!(error.contains(REGISTRY_URL), "{error}");
	}

	/// A registry whose `wingreg` records its arguments and exits with `code`.
	#[cfg(unix)]
	fn fake_registry(dir: &Path, code: i32) -> PathBuf {
		let package = dir.join("tools/wingreg");
		std::fs::create_dir_all(&package).unwrap();
		std::fs::write(package.join("__init__.py"), "").unwrap();
		std::fs::write(
			package.join("__main__.py"),
			format!(
				"import os, sys\n\
				 open(os.path.join(os.path.dirname(__file__), 'args.txt'), 'w').write(\n\
				 \"\\n\".join(sys.argv[1:] + [os.environ.get('WING_ADAPTER_TEST', '')]))\n\
				 sys.exit({code})\n"
			),
		)
		.unwrap();
		package.join("args.txt")
	}

	// WINGDRIVE_ADAPTER_PYTHON is process-wide, so the two runs share one test.
	#[cfg(unix)]
	#[tokio::test]
	async fn validate_runs_the_registry_checks_with_the_chosen_python() {
		if !found(Command::new("python3").arg("--version")).await {
			return;
		}
		std::env::set_var("WINGDRIVE_ADAPTER_PYTHON", "python3");

		let passing = tempfile::tempdir().unwrap();
		let args_file = fake_registry(passing.path(), 0);
		run(validate_args(
			&fixture_adapter(),
			Some(passing.path()),
			false,
		))
		.await
		.unwrap();
		let recorded = std::fs::read_to_string(&args_file).unwrap();
		let lines: Vec<&str> = recorded.lines().collect();
		assert_eq!(lines[0], "check");
		assert!(lines[1].ends_with("notes"), "{recorded}");
		assert_eq!(lines[2], "--run-code");
		assert!(!lines[3].is_empty(), "the harness binary is passed on");

		let failing = tempfile::tempdir().unwrap();
		let args_file = fake_registry(failing.path(), 1);
		let error = run(validate_args(
			&fixture_adapter(),
			Some(failing.path()),
			true,
		))
		.await
		.unwrap_err()
		.to_string();
		assert_eq!(error, "the adapter does not pass the registry checks");
		assert!(
			!std::fs::read_to_string(&args_file)
				.unwrap()
				.contains("--run-code"),
			"--static skips the code checks"
		);

		std::env::remove_var("WINGDRIVE_ADAPTER_PYTHON");
	}

	#[test]
	fn ids_and_names_follow_the_registry_schema() {
		for id in ["abc", "my-notes", "a1b", &"a".repeat(40)] {
			assert!(valid_id(id), "{id}");
		}
		for id in [
			"ab",
			"1abc",
			"-abc",
			"abc-",
			"My-notes",
			"my_notes",
			&"a".repeat(41),
		] {
			assert!(!valid_id(id), "{id}");
		}
		assert_eq!(name_from_id("my-notes"), "My notes");
		assert_eq!(name_from_id("abc"), "Abc");
	}

	/// A registry checkout with only `templates/python`, like the real template.
	fn template_registry(dir: &Path) {
		let template = dir.join("templates/python");
		std::fs::create_dir_all(template.join("__pycache__")).unwrap();
		std::fs::create_dir_all(template.join("fixtures/case")).unwrap();
		std::fs::write(
			template.join("adapter.toml"),
			"[adapter]\nid = \"text-notes\"\nname = \"Text notes\"\nhomepage = \"https://github.com/you/wingdrive-adapter-text-notes\"\n",
		)
		.unwrap();
		std::fs::write(
			template.join("README.md"),
			"# Text notes\n\nText notes are notes.\n",
		)
		.unwrap();
		std::fs::write(template.join("fixtures/case/config.json"), "{}").unwrap();
		std::fs::write(template.join("__pycache__/sync.cpython.pyc"), "x").unwrap();
	}

	#[tokio::test]
	async fn init_copies_the_template_and_renames_the_adapter() {
		let tmp = tempfile::tempdir().unwrap();
		template_registry(tmp.path());
		let dir = tmp.path().join("my-notes");
		run(AdapterCmd::Init(InitArgs {
			dir: dir.clone(),
			lang: TemplateLang::Python,
			name: None,
			registry: Some(tmp.path().to_path_buf()),
		}))
		.await
		.unwrap();
		let manifest = std::fs::read_to_string(dir.join("adapter.toml")).unwrap();
		assert!(manifest.contains("id = \"my-notes\""), "{manifest}");
		assert!(manifest.contains("name = \"My notes\""), "{manifest}");
		assert!(
			manifest.contains("wingdrive-adapter-my-notes"),
			"{manifest}"
		);
		let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
		assert!(readme.starts_with("# My notes\n"), "{readme}");
		assert!(
			readme.contains("Text notes are notes"),
			"only the title changes"
		);
		assert!(dir.join("fixtures/case/config.json").is_file());
		assert!(!dir.join("__pycache__").exists());

		// The folder now exists and is not empty.
		let again = run(AdapterCmd::Init(InitArgs {
			dir: dir.clone(),
			lang: TemplateLang::Python,
			name: Some("Other".into()),
			registry: Some(tmp.path().to_path_buf()),
		}))
		.await
		.unwrap_err()
		.to_string();
		assert!(again.contains("not empty"), "{again}");
	}

	#[tokio::test]
	async fn init_refuses_bad_ids_and_a_registry_without_templates() {
		let tmp = tempfile::tempdir().unwrap();
		let init = |dir: PathBuf, lang| {
			run(AdapterCmd::Init(InitArgs {
				dir,
				lang,
				name: None,
				registry: Some(tmp.path().to_path_buf()),
			}))
		};
		let error = init(tmp.path().join("Bad_Id"), TemplateLang::Python)
			.await
			.unwrap_err()
			.to_string();
		assert!(error.contains("cannot be an adapter id"), "{error}");
		let error = init(tmp.path().join("my-notes"), TemplateLang::Rust)
			.await
			.unwrap_err()
			.to_string();
		assert!(error.contains("templates/rust is missing"), "{error}");
		let error = init(tmp.path().join("my-notes"), TemplateLang::Python)
			.await
			.unwrap_err()
			.to_string();
		assert!(error.contains("templates/python is missing"), "{error}");
	}

	#[tokio::test]
	async fn init_renames_the_rust_package_and_program() {
		let tmp = tempfile::tempdir().unwrap();
		let template = tmp.path().join("templates/rust");
		std::fs::create_dir_all(template.join(".github/workflows")).unwrap();
		std::fs::create_dir_all(template.join("target/release")).unwrap();
		std::fs::write(
			template.join("adapter.toml"),
			"[adapter]\nid = \"text-notes\"\nname = \"Text notes\"\n[adapter.runtime]\nkind = \"binary\"\nentry = \"bin/text-notes\"\n",
		)
		.unwrap();
		std::fs::write(
			template.join("Cargo.toml"),
			"[package]\nname = \"text-notes\"\n",
		)
		.unwrap();
		std::fs::write(
			template.join("Cargo.lock"),
			"[[package]]\nname = \"text-notes\"\n",
		)
		.unwrap();
		std::fs::write(
			template.join(".github/workflows/test.yml"),
			"cp target/release/text-notes bin/\n",
		)
		.unwrap();
		std::fs::write(template.join("target/release/text-notes"), "binary").unwrap();
		std::fs::create_dir_all(template.join("tests")).unwrap();
		std::fs::write(
			template.join("tests/sync.rs"),
			"env!(\"CARGO_BIN_EXE_text-notes\")",
		)
		.unwrap();
		let dir = tmp.path().join("mail-dir");
		run(AdapterCmd::Init(InitArgs {
			dir: dir.clone(),
			lang: TemplateLang::Rust,
			name: Some("Mail".into()),
			registry: Some(tmp.path().to_path_buf()),
		}))
		.await
		.unwrap();
		let manifest = std::fs::read_to_string(dir.join("adapter.toml")).unwrap();
		assert!(manifest.contains("entry = \"bin/mail-dir\""), "{manifest}");
		assert!(manifest.contains("name = \"Mail\""), "{manifest}");
		for file in ["Cargo.toml", "Cargo.lock"] {
			let text = std::fs::read_to_string(dir.join(file)).unwrap();
			assert!(text.contains("name = \"mail-dir\""), "{file}: {text}");
		}
		let workflow = std::fs::read_to_string(dir.join(".github/workflows/test.yml")).unwrap();
		assert!(workflow.contains("release/mail-dir"), "{workflow}");
		let tests = std::fs::read_to_string(dir.join("tests/sync.rs")).unwrap();
		assert!(tests.contains("CARGO_BIN_EXE_mail-dir"), "{tests}");
		assert!(!dir.join("target").exists(), "build output is not copied");
	}

	#[test]
	fn pack_writes_an_archive_icon_and_index_that_the_store_installs() {
		let tmp = tempfile::tempdir().unwrap();
		let adapter = tmp.path().join("notes");
		copy_tree(&fixture_adapter(), &adapter);
		let out = tmp.path().join("registry");
		pack(&PackArgs {
			dir: adapter.clone(),
			out: out.clone(),
		})
		.unwrap();
		let archive = std::fs::read(out.join("notes-1.0.0.tar.gz")).unwrap();
		let index: serde_json::Value =
			serde_json::from_slice(&std::fs::read(out.join("index.json")).unwrap()).unwrap();
		assert_eq!(index["sequence"], 1);
		let entry = &index["adapters"][0];
		assert_eq!(entry["trust"], "community");
		assert_eq!(entry["artifacts"][0]["url"], "notes-1.0.0.tar.gz");
		assert_eq!(
			entry["artifacts"][0]["sha256"],
			wing_archive::store::sha256_hex(&archive)
		);

		// The entry parses as a store adapter and its archive installs.
		let mut parsed: wing_archive::store::StoreAdapter =
			serde_json::from_value(entry.clone()).unwrap();
		parsed.platforms = vec![wing_archive::store::current_os().to_string()];
		let store =
			wing_archive::store::Store::with_keys(tmp.path().join("store"), vec![]).unwrap();
		store.install(&parsed, &archive).unwrap();
		assert!(store.installed_dir().join("notes/sync.py").is_file());

		// Packing again replaces the entry and raises the sequence.
		pack(&PackArgs {
			dir: adapter,
			out: out.clone(),
		})
		.unwrap();
		let index: serde_json::Value =
			serde_json::from_slice(&std::fs::read(out.join("index.json")).unwrap()).unwrap();
		assert_eq!(index["sequence"], 2);
		assert_eq!(index["adapters"].as_array().unwrap().len(), 1);
		assert_eq!(
			std::fs::read(out.join("notes-1.0.0.tar.gz")).unwrap(),
			archive,
			"the same files pack to the same bytes"
		);

		let error = pack(&PackArgs {
			dir: tmp.path().join("missing"),
			out,
		})
		.unwrap_err()
		.to_string();
		assert!(error.contains("is not a folder"), "{error}");
	}

	#[tokio::test]
	async fn git_and_probes_report_failures() {
		let tmp = tempfile::tempdir().unwrap();
		let error = git(tmp.path(), &["not-a-git-command"])
			.await
			.unwrap_err()
			.to_string();
		assert!(
			error == "git not-a-git-command failed" || error == "git is not installed",
			"{error}"
		);
		assert!(!found(&mut Command::new("wingdrive-no-such-binary")).await);
	}
}
