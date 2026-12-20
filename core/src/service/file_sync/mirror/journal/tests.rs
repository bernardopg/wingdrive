use super::super::plan::describe;
use super::*;
use std::process::Command;

fn fixture(base: &Path) -> Result<Journal> {
	let a = base.join("a");
	let b = base.join("b");
	fs::create_dir_all(a.join("folder"))?;
	fs::create_dir_all(b.join("extra"))?;
	fs::write(a.join("a.txt"), b"new")?;
	fs::write(a.join("folder/added"), b"added")?;
	fs::write(b.join("a.txt"), b"old")?;
	fs::write(b.join("extra/keep"), b"original")?;
	let source = Snapshot::read(&a)?;
	let target = Snapshot::read(&b)?;
	Ok(Journal {
		id: Uuid::new_v4(),
		conduit: Uuid::new_v4(),
		generation: 42,
		summary: describe(&source.entries, &target.entries, None),
		source,
		target,
		remove: true,
	})
}

#[test]
fn failures_keep_the_destination_recoverable() -> Result<()> {
	for fault in ["full", "changed", "digest", "after_removal"] {
		let dir = tempfile::tempdir()?;
		let j = fixture(dir.path())?;
		let _guard = lock(dir.path())?;
		j.begin(dir.path())?;
		let mut injected = false;
		let result = j.apply(|step, path| {
			match (fault, step) {
				("full", "write") => {
					injected = true;
					return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
				}
				("changed", "before_cleanup") => fs::write(j.source.root.join("a.txt"), b"NEW")?,
				("digest", "staged") => fs::write(path, b"bad")?,
				("after_removal", "removed") => {
					injected = true;
					anyhow::bail!("interrupted")
				}
				_ => return Ok(()),
			}
			injected = true;
			Ok(())
		});
		assert!(injected && result.is_err(), "{fault}");
		assert_eq!(recover(dir.path(), j.conduit, None)?, Some(42));
		j.verify(&j.target.entries)?;
		assert_eq!(recover(dir.path(), j.conduit, None)?, None);
	}
	Ok(())
}

#[test]
fn crash_worker() -> Result<()> {
	let Some(dir) = std::env::var_os("WING_TEST_MIRROR_CRASH_DIR") else {
		return Ok(());
	};
	let dir = PathBuf::from(dir);
	let _guard = lock(&dir)?;
	let j: Journal = serde_json::from_reader(File::open(dir.join("pending.json"))?)?;
	let phase = std::env::var("WING_TEST_MIRROR_PHASE")?;
	j.apply(|step, _| {
		if phase == step {
			std::process::exit(73)
		}
		Ok(())
	})
}

#[test]
fn restart_reconciles_every_transition() -> Result<()> {
	for phase in [
		"intent",
		"write",
		"staged",
		"retained",
		"promoted",
		"before_cleanup",
		"removed",
		"verified",
	] {
		let dir = tempfile::tempdir()?;
		let j = fixture(dir.path())?;
		j.begin(dir.path())?;
		let status = Command::new(std::env::current_exe()?)
			.arg("journal::tests::crash_worker")
			.env("WING_TEST_MIRROR_CRASH_DIR", dir.path())
			.env("WING_TEST_MIRROR_PHASE", phase)
			.status()?;
		assert_eq!(status.code(), Some(73), "{phase}");
		let _guard = lock(dir.path())?;
		assert_eq!(recover(dir.path(), j.conduit, None)?, Some(42));
		j.verify(&j.target.entries)?;
	}
	Ok(())
}

#[test]
fn restore_refuses_external_edits_and_replays_once() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let j = fixture(dir.path())?;
	j.begin(dir.path())?;
	j.apply(|_, _| Ok(()))?;
	j.finish(dir.path())?;
	let path = j.target.root.join("a.txt");
	fs::write(&path, b"external")?;
	assert!(recover(dir.path(), j.conduit, Some(j.id)).is_err());
	assert_eq!(fs::read(&path)?, b"external");
	fs::write(&path, b"new")?;
	assert_eq!(recover(dir.path(), j.conduit, Some(j.id))?, Some(42));
	j.verify(&j.target.entries)?;
	assert!(recover(dir.path(), j.conduit, Some(j.id)).is_err());
	Ok(())
}
