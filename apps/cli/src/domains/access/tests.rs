use super::*;
use wing_core::timestamp::Timestamp;

/// A library that gives `given` to the device and `switch` to every paired one.
fn library(id: u128, given: Option<Role>, switch: Option<Role>, can_change: bool) -> DeviceLibrary {
	DeviceLibrary {
		library_id: Uuid::from_u128(id),
		library_name: format!("Library {id}"),
		role: given.max(switch),
		given,
		every_paired_device: switch,
		can_change,
		manager_name: (!can_change).then(|| "Laptop".into()),
	}
}

fn access(libraries: Vec<DeviceLibrary>) -> DeviceAccess {
	DeviceAccess {
		device_id: Uuid::from_u128(9),
		device_name: "Phone".into(),
		choice: None,
		introduced: false,
		libraries,
	}
}

fn chosen(choice: DeviceChoice) -> Vec<(u128, Role)> {
	match choice {
		DeviceChoice::Libraries { libraries } => libraries
			.into_iter()
			.map(|library| (library.library_id.as_u128(), library.role))
			.collect(),
		other => panic!("unexpected {other:?}"),
	}
}

#[test]
fn one_library_changes_and_the_others_keep_their_role() {
	let current = access(vec![
		// Every paired device is more here, and that is no choice for this one.
		library(1, Some(Role::Viewer), Some(Role::Editor), true),
		library(2, Some(Role::Editor), None, true),
		library(3, None, None, true),
		library(4, None, Some(Role::Viewer), true),
		library(5, Some(Role::Editor), None, false),
		library(6, Some(Role::Viewer), Some(Role::Editor), false),
		library(7, Some(Role::Manager), None, false),
		library(8, None, None, false),
	]);
	let with = |id: u128, role| chosen(with_library(&current, Uuid::from_u128(id), role));
	let (view, edit) = (Role::Viewer, Role::Editor);
	assert_eq!(
		with(1, Some(edit)),
		[(2, edit), (5, edit), (6, edit), (1, edit)]
	);
	assert_eq!(with(2, None), [(1, view), (5, edit), (6, edit)]);
	assert_eq!(
		with(3, Some(view)),
		[(1, view), (2, edit), (5, edit), (6, edit), (3, view)]
	);
	// A request about a library managed elsewhere must still reach its manager check.
	assert_eq!(with(5, None), [(1, view), (2, edit), (6, edit)]);
}

fn registered(id: u128, name: &str, paired: bool, this_device: bool) -> LibraryDevice {
	LibraryDevice {
		device_id: Some(Uuid::from_u128(id)),
		name: name.into(),
		kind: Some("laptop".into()),
		joined_at: Some(Timestamp::now()),
		this_device,
		paired,
		role: None,
		since: None,
	}
}

#[test]
fn only_registered_and_paired_devices_can_be_confirmed() {
	let access = LibraryAccess {
		library_id: Uuid::from_u128(1),
		library_name: "Photos".into(),
		manager_name: None,
		managed_here: false,
		code: None,
		every_paired_device: None,
		devices: vec![
			registered(1, "Desk", false, true),
			registered(2, "Phone", true, false),
			registered(3, "Stranger", false, false),
			registered(4, "Tablet", true, false),
			registered(5, "tablet", true, false),
		],
	};
	let pick = |wanted: &str| pick_registered(&access, &[wanted.to_string()]);
	assert_eq!(pick("phone").unwrap()[0].device_id, Uuid::from_u128(2));
	assert_eq!(pick("phone").unwrap()[0].role, Role::Editor);
	for nobody in ["Desk", "Stranger", "Printer"] {
		let error = pick(nobody).unwrap_err().to_string();
		assert!(
			error.contains(nobody) && error.contains("Photos"),
			"{error}"
		);
	}
	assert!(pick("Tablet").unwrap_err().to_string().contains("Several"));
	let by_id = pick(&Uuid::from_u128(5).to_string()).unwrap();
	assert_eq!(by_id[0].device_id, Uuid::from_u128(5));
}

fn request(id: u128, device: &str, question: AccessQuestion) -> AccessRequest {
	AccessRequest {
		id: Uuid::from_u128(id),
		device_id: Uuid::from_u128(id + 100),
		device_name: device.into(),
		at: Timestamp::now(),
		question,
	}
}

#[test]
fn a_question_is_named_by_its_id_or_its_device_and_reads_as_a_sentence() {
	let manager = AccessQuestion::Manager {
		library_id: Uuid::from_u128(1),
		library_name: "Photos".into(),
		code: "1234 5678 9012".into(),
		replaces: false,
	};
	let library = AccessQuestion::Library {
		library_id: Uuid::from_u128(2),
		library_name: "Music".into(),
	};
	let all = vec![
		request(1, "Laptop", manager.clone()),
		request(2, "Tablet", library),
		request(3, "Tablet", AccessQuestion::Look),
	];
	let pick = |wanted| pick_request(all.clone(), wanted).map(|r| r.id.as_u128());
	assert_eq!(pick(Some("laptop")).unwrap(), 1);
	let third = all[2].id.to_string();
	assert_eq!(pick(Some(&third)).unwrap(), 3);
	assert!(pick(Some("Tablet"))
		.unwrap_err()
		.to_string()
		.contains("Several"));
	assert!(pick(None).unwrap_err().to_string().contains("Several"));
	assert!(pick(Some("Phone"))
		.unwrap_err()
		.to_string()
		.contains("No such"));
	assert_eq!(pick_request(all[..1].to_vec(), None).unwrap().id, all[0].id);

	let text = describe(&all[0]);
	assert!(text.contains("Photos") && text.contains("1234 5678 9012"));
	assert!(!text.contains("instead"));
	assert!(describe(&all[1]).contains("Music"));
	assert!(describe(&all[2]).contains("sees none"));
	let AccessQuestion::Manager {
		library_id,
		library_name,
		code,
		..
	} = manager
	else {
		unreachable!()
	};
	let replacing = AccessQuestion::Manager {
		library_id,
		library_name,
		code,
		replaces: true,
	};
	assert!(describe(&request(4, "Laptop", replacing)).contains("instead of the computer"));
}

#[test]
fn a_choice_and_a_role_have_words() {
	let mut device = access(vec![]);
	for (choice, words) in [
		(None, "nobody chose yet"),
		(
			Some(StandingChoice::Everything(Role::Viewer)),
			"everything, as viewer",
		),
		(Some(StandingChoice::Chosen), "only what you chose"),
		(Some(StandingChoice::Nothing), "nothing, only Wingdrop"),
	] {
		device.choice = choice;
		assert_eq!(describe_choice(&device), words);
	}
	assert_eq!(
		describe_library(&library(1, None, None, true)),
		"Library 1: no access"
	);
	assert_eq!(
		describe_library(&library(1, Some(Role::Editor), None, false)),
		"Library 1: editor (managed by Laptop)"
	);
	let viewer = Some(Role::Viewer);
	assert_eq!(
		describe_library(&library(1, viewer, Some(Role::Editor), false)),
		"Library 1: editor (as every paired device, managed by Laptop)"
	);
	assert_eq!(
		describe_library(&library(1, viewer, viewer, true)),
		"Library 1: viewer"
	);
}
