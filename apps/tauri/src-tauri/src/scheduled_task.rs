//! The Windows scheduled task that starts the daemon at login.
//!
//! `schtasks /Create /XML` reads a Task Scheduler definition. The text is built here, apart from
//! the `schtasks` calls in `main.rs`, so the Linux test run checks it too.

use std::path::Path;

/// The tasks that can start the daemon of `instance`. The default one can still have the task from
/// before the rename.
pub fn task_names(instance: Option<&str>) -> Vec<String> {
	let mut names = vec![wing_daemon_address::scheduled_task_name(instance)];
	if instance.is_none() {
		names.push("SpacedriveDaemon".to_string());
	}
	names
}

/// Escapes text for an XML element or attribute value.
///
/// A folder such as `C:\Users\Ana & Bia\WingDrive` made the whole definition invalid before.
pub fn xml_escape(value: &str) -> String {
	let mut escaped = String::with_capacity(value.len());
	for character in value.chars() {
		match character {
			'&' => escaped.push_str("&amp;"),
			'<' => escaped.push_str("&lt;"),
			'>' => escaped.push_str("&gt;"),
			'"' => escaped.push_str("&quot;"),
			'\'' => escaped.push_str("&apos;"),
			_ => escaped.push(character),
		}
	}
	escaped
}

/// Quotes one argument so the C runtime's `CommandLineToArgvW` rules give it back unchanged.
///
/// Backslashes count only before a quote: `C:\data\` written as `"C:\data\"` would end with an
/// escaped quote and swallow the rest of the line, so trailing backslashes are doubled.
fn windows_argument(value: &str) -> String {
	let mut quoted = String::from("\"");
	let mut backslashes = 0;
	for character in value.chars() {
		match character {
			'\\' => backslashes += 1,
			'"' => {
				quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
				quoted.push('"');
				backslashes = 0;
			}
			_ => {
				quoted.extend(std::iter::repeat_n('\\', backslashes));
				quoted.push(character);
				backslashes = 0;
			}
		}
	}
	quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
	quoted.push('"');
	quoted
}

/// The account the task belongs to, as `DOMAIN\user`, from the environment of the user's session.
pub fn current_user() -> Option<String> {
	let user = std::env::var("USERNAME")
		.ok()
		.filter(|user| !user.is_empty())?;
	let domain = std::env::var("USERDOMAIN")
		.or_else(|_| std::env::var("COMPUTERNAME"))
		.ok()
		.filter(|domain| !domain.is_empty());
	Some(match domain {
		Some(domain) => format!("{domain}\\{user}"),
		None => user,
	})
}

/// The task definition that runs `daemon_path --data-dir base_data_dir` when `user` logs in, with
/// the name of the instance when it has one.
///
/// The logon trigger and the principal name `user`. A logon trigger without a user fires for
/// anyone who logs in, and only an administrator may register that: the app runs without
/// elevation, so `schtasks /Create` failed with "Access is denied". A task the user registers
/// for themselves can also be deleted by the uninstaller, which runs without elevation too.
pub fn task_xml(
	daemon_path: &Path,
	base_data_dir: &Path,
	instance: Option<&str>,
	user: &str,
) -> String {
	let user = xml_escape(user);
	let command = xml_escape(&windows_argument(&daemon_path.to_string_lossy()));
	let instance = instance.map_or_else(String::new, |name| format!(" --instance {name}"));
	let arguments = xml_escape(&format!(
		"--data-dir {}{instance}",
		windows_argument(&base_data_dir.to_string_lossy())
	));
	format!(
		r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>WingDrive Daemon Background Service</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal>
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions>
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
	)
}

/// Encodes the definition as UTF-16LE with a byte order mark.
///
/// The XML declares UTF-16, which is what Task Scheduler writes and expects. The file used to be
/// written as UTF-8 under that declaration, which an XML parser rejects.
pub fn task_file_bytes(xml: &str) -> Vec<u8> {
	let mut bytes = Vec::with_capacity(2 + xml.len() * 2);
	bytes.extend_from_slice(&[0xFF, 0xFE]);
	for unit in xml.encode_utf16() {
		bytes.extend_from_slice(&unit.to_le_bytes());
	}
	bytes
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::PathBuf;

	#[test]
	fn xml_special_characters_are_escaped() {
		assert_eq!(
			xml_escape(r#"a&b<c>d"e'f"#),
			"a&amp;b&lt;c&gt;d&quot;e&apos;f"
		);
	}

	#[test]
	fn arguments_survive_windows_command_line_parsing() {
		assert_eq!(
			windows_argument(r"C:\Program Files\WingDrive"),
			r#""C:\Program Files\WingDrive""#
		);
		// A trailing backslash must not escape the closing quote.
		assert_eq!(windows_argument(r"C:\data\"), r#""C:\data\\""#);
		// Embedded quotes are escaped, with the backslashes before them doubled.
		assert_eq!(windows_argument(r#"a\"b"#), r#""a\\\"b""#);
		assert_eq!(windows_argument("plain"), r#""plain""#);
	}

	#[test]
	fn task_runs_the_daemon_on_the_data_folder() {
		let xml = task_xml(
			&PathBuf::from(r"C:\Program Files\WingDrive\wing-daemon.exe"),
			&PathBuf::from(r"C:\Users\Ana & Bia\AppData\Roaming\WingDrive"),
			None,
			r"PC-ANA\Ana & Bia",
		);
		assert!(xml.contains(
			r#"<Command>&quot;C:\Program Files\WingDrive\wing-daemon.exe&quot;</Command>"#
		));
		assert!(xml.contains(
			r#"<Arguments>--data-dir &quot;C:\Users\Ana &amp; Bia\AppData\Roaming\WingDrive&quot;</Arguments>"#
		));
		assert!(xml.contains("<LogonTrigger>"));
		// Trigger and principal name the user, so a user without elevation can register it.
		assert_eq!(
			xml.matches(r"<UserId>PC-ANA\Ana &amp; Bia</UserId>")
				.count(),
			2
		);
		// No raw ampersand is left: every one starts an entity.
		assert!(!xml.contains("& "));
	}

	#[test]
	fn the_task_of_a_named_instance_names_it() {
		let xml = task_xml(
			&PathBuf::from("wing-daemon.exe"),
			&PathBuf::from(r"C:\data"),
			Some("dev"),
			"me",
		);
		assert!(
			xml.contains(r"<Arguments>--data-dir &quot;C:\data&quot; --instance dev</Arguments>"),
			"{xml}"
		);
		assert_eq!(task_names(Some("dev")), ["WingDriveDaemon-dev"]);
		assert_eq!(task_names(None), ["WingDriveDaemon", "SpacedriveDaemon"]);
	}

	#[test]
	fn task_file_is_utf16_with_a_byte_order_mark() {
		let bytes = task_file_bytes("<?xml é?>");
		assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
		let (pairs, rest) = bytes[2..].as_chunks::<2>();
		assert!(rest.is_empty());
		let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
		assert_eq!(String::from_utf16(&units).unwrap(), "<?xml é?>");
	}
}
