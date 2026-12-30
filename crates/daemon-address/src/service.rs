//! # Names of the login services
//!
//! `wing daemon install` and the desktop app both register the daemon to start at login. With the
//! same names each of them finds, starts and removes what the other one made, and the service of
//! one instance never takes the place of another one's.

/// The systemd user unit.
pub fn systemd_unit_name(instance: Option<&str>) -> String {
	named("wingdrive-daemon", '@', instance) + ".service"
}

/// The label of the LaunchAgent on macOS. Its file has the same name with `.plist`.
pub fn launch_agent_label(instance: Option<&str>) -> String {
	named("com.wingdrive.daemon", '.', instance)
}

/// The scheduled task on Windows.
pub fn scheduled_task_name(instance: Option<&str>) -> String {
	named("WingDriveDaemon", '-', instance)
}

fn named(base: &str, separator: char, instance: Option<&str>) -> String {
	match instance {
		Some(instance) => format!("{base}{separator}{instance}"),
		None => base.to_string(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_instance_has_services_of_its_own() {
		assert_eq!(systemd_unit_name(None), "wingdrive-daemon.service");
		assert_eq!(
			systemd_unit_name(Some("photos")),
			"wingdrive-daemon@photos.service"
		);
		assert_eq!(launch_agent_label(None), "com.wingdrive.daemon");
		assert_eq!(
			launch_agent_label(Some("photos")),
			"com.wingdrive.daemon.photos"
		);
		assert_eq!(scheduled_task_name(None), "WingDriveDaemon");
		assert_eq!(
			scheduled_task_name(Some("photos")),
			"WingDriveDaemon-photos"
		);
	}
}
