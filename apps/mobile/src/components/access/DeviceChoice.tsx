import { useRef, useState, type ComponentRef, type ReactNode } from "react";
import { FlatList, Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { everythingRole } from "@wingdrive/ts-client";
import type { DeviceAccess, DeviceLibrary, SetDeviceAccessOutput, UnchangedLibrary } from "@wingdrive/ts-client/generated/types";
import { useCoreAction } from "../../client";
import { displayName } from "../../utils/defaultNames";
import { QuestionsBehind, WideButton } from "../QuestionSheet";
import { Hint, OptionRow, RolePicker } from "./AccessParts";
import {
	ANSWER_TEXT,
	answerMessage,
	answerOf,
	choiceOf,
	describeProblem,
	lockedMessage,
	managedFromNow,
	originMessage,
	roleText,
	ROLES,
	rolesNow,
	unchangedMessage,
	type Answer,
	type GivenRole,
} from "./accessLogic";
import { refreshAccess } from "./useAccess";

const ANSWERS = [
	["everything", "Every library of this phone, also one that you add later. It can add, change and delete files."],
	["libraries", "You pick the libraries, and what it may do in each one."],
	["nothing", "It sees no library. It can still offer you files, and you answer each time."],
] as const satisfies readonly (readonly [Answer, string])[];

const NO_ACCESS_OR_ROLE = [null, ...ROLES] as const;

/**
 * "What may this device see?", for the question after a pairing and for the page of the device.
 *
 * It starts with the answer that is in force, and with none when nobody answered. After saving it
 * shows what the core gave back, with every library that stayed as it was.
 */
export function DeviceChoice({
	access,
	asks = false,
	onAnswer,
	onClose,
}: {
	access: DeviceAccess;
	/** The app asks by itself, so there is a button to answer later. A page has its own way back. */
	asks?: boolean;
	/** The answer is on its way */
	onAnswer?: () => void;
	/** Put aside without an answer, or answered and read */
	onClose: () => void;
}) {
	const { t } = useTranslation("common");
	const queryClient = useQueryClient();
	const { mutateAsync } = useCoreAction("access.set_device");
	const [pickedRole, setPickedRole] = useState<GivenRole | null>(null);
	const [picked, setPicked] = useState<Answer | null>(null);
	const [changed, setChanged] = useState<Record<string, GivenRole | null>>({});
	const [saving, setSaving] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const [result, setResult] = useState<SetDeviceAccessOutput | null>(null);
	const list = useRef<ComponentRef<typeof FlatList<DeviceLibrary>>>(null);
	const headerHeight = useRef(0);
	const showLibraries = useRef(false);

	if (result) return <ChoiceResult result={result} onDone={onClose} />;

	const answer = picked ?? answerOf(access);
	const currentRole = everythingRole(access);
	const allRole = pickedRole ?? currentRole ?? "editor";
	const roles: Record<string, GivenRole> = rolesNow(access);
	for (const [id, role] of Object.entries(changed)) {
		if (role) roles[id] = role;
		else delete roles[id];
	}
	// The answer of an earlier pairing counts for this one only when the person gives it again.
	const touched = pickedRole !== null || picked !== null || Object.keys(changed).length > 0 || access.choice == null;
	const managed = managedFromNow(answer, roles, access).map((name) => displayName(name, t));
	const open = access.libraries.filter((library) => library.role).map((library) => displayName(library.library_name, t));

	const pick = (value: Answer) => {
		// On a small phone the libraries come below the answers, where nobody would look for them.
		showLibraries.current = value === "libraries" && answer !== "libraries";
		setPicked(value);
	};
	const save = async () => {
		if (!answer || saving) return;
		setSaving(true);
		setError(null);
		onAnswer?.();
		try {
			setResult(await mutateAsync({ device_id: access.device_id, choice: choiceOf(answer, roles, access, allRole) }));
		} catch (reason) {
			setError(t(describeProblem(reason)));
		} finally {
			setSaving(false);
			void refreshAccess(queryClient);
		}
	};

	return (
		<>
			<FlatList
				ref={list}
				data={answer === "libraries" ? access.libraries : []}
				keyExtractor={(library) => library.library_id}
				onContentSizeChange={() => {
					if (!showLibraries.current) return;
					showLibraries.current = false;
					list.current?.scrollToOffset({ offset: Math.max(0, headerHeight.current - 80), animated: true });
				}}
				ListHeaderComponent={
					<View onLayout={(event) => { headerHeight.current = event.nativeEvent.layout.height; }}>
						<Text accessibilityRole="header" className="text-ink text-lg font-semibold">
							{t("What may this device see?")}
						</Text>
						{asks && <Text className="text-ink text-base mt-1">{access.device_name}</Text>}
						<Text className="text-ink-dull text-sm mt-1 mb-3">
							{answerOf(access) === null && open.length > 0
								? t("It already has access to: {{libraries}}.", { libraries: open.join(", ") })
								: t(
										access.introduced && answerOf(access) === null
											? "Another device introduced it. It sees nothing before you answer."
											: "Pairing alone shows it nothing. You decide.",
									)}
						</Text>
						<View accessibilityRole="radiogroup">
							{ANSWERS.map(([value, description]) => {
								const viewOnly = value === "everything" && allRole === "viewer";
								return (
									<OptionRow
										key={value}
										label={t(viewOnly ? "Everything, but only to view" : ANSWER_TEXT[value])}
										description={t(viewOnly ? "It can view all libraries on this phone, including ones you add later." : description)}
										selected={answer === value}
										disabled={saving}
										onPress={() => pick(value)}
									/>
								);
							})}
						</View>
						{answer === "everything" && currentRole === "viewer" && (
							<RolePicker of={access.device_name} value={allRole} options={ROLES} disabled={saving} onChange={setPickedRole} />
						)}
						{answer === "libraries" && access.libraries.length === 0 && (
							<Text className="text-ink-dull py-3">{t("This phone has no open library.")}</Text>
						)}
					</View>
				}
				renderItem={({ item }) => (
					<LibraryRow
						library={item}
						role={roles[item.library_id] ?? null}
						disabled={saving}
						onChange={(role) => setChanged({ ...changed, [item.library_id]: role })}
					/>
				)}
				ListFooterComponent={
					<View className="pt-1 pb-3">
						{answer === "libraries" && (
							<Hint>{t("“Only what I choose” does not take away what “Every paired device” gives.")}</Hint>
						)}
						{answer === "nothing" && open.length > 0 && (
							<Hint>
								{t("It then stops exchanging changes with this phone in: {{libraries}}.", { libraries: open.join(", ") })}
							</Hint>
						)}
						{managed.length > 0 && (
							<Hint>
								{t(
									"This phone then manages: {{libraries}}. If it breaks or is lost, the access stays as it is and nobody can change it.",
									{ libraries: managed.join(", ") },
								)}
							</Hint>
						)}
						<Hint>{t("A device keeps what it already copied, also after its access ends.")}</Hint>
					</View>
				}
			/>
			<View className="pt-3 gap-2 border-t border-app-line">
				{error && (
					<Text accessibilityRole="alert" className="text-status-error">
						{error}
					</Text>
				)}
				<WideButton
					label={t("Save")}
					variant="accent"
					busy={saving}
					disabled={!answer || !touched}
					onPress={() => void save()}
				/>
				{asks && (
					<>
						<WideButton label={t("Decide later")} variant="plain" disabled={saving} onPress={onClose} />
						<Text className="text-ink-dull text-sm text-center">
							{t("Without an answer, this device gets nothing more.")}
						</Text>
						<QuestionsBehind />
					</>
				)}
			</View>
		</>
	);
}

/** One library in "Only what I choose", with a role to pick or the reason why there is none to pick. */
function LibraryRow({
	library,
	role,
	disabled,
	onChange,
}: {
	library: DeviceLibrary;
	role: GivenRole | null;
	disabled: boolean;
	onChange: (role: GivenRole | null) => void;
}) {
	const { t } = useTranslation("common");
	const name = displayName(library.library_name, t);
	const locked = lockedMessage(library);
	const every = library.every_paired_device;
	return (
		<LibraryFrame name={name}>
			{locked ? (
				<>
					<Text className="text-ink">{t(roleText(library.role))}</Text>
					<Text className="text-ink-dull text-sm">{t(locked.key, { ...locked.values })}</Text>
				</>
			) : (
				<RolePicker of={name} value={role} options={NO_ACCESS_OR_ROLE} disabled={disabled} onChange={onChange} />
			)}
			{every && (
				<Text className="text-ink-dull text-sm">
					{t(every === "viewer" ? "Every paired device can view this library." : "Every paired device can edit this library.")}
				</Text>
			)}
		</LibraryFrame>
	);
}

function LibraryFrame({ name, children }: { name: string; children: ReactNode }) {
	return (
		<View className="border-t border-app-line py-3 gap-1.5">
			<Text className="text-ink text-base font-medium">{name}</Text>
			{children}
		</View>
	);
}

/** The role of a device in one library and where it comes from. */
export function LibraryAccessRow({ library }: { library: DeviceLibrary }) {
	const { t } = useTranslation("common");
	const origin = originMessage(library);
	return (
		<LibraryFrame name={displayName(library.library_name, t)}>
			<Text className="text-ink">{t(roleText(library.role))}</Text>
			{origin && <Text className="text-ink-dull text-sm">{t(origin.key, { ...origin.values })}</Text>}
		</LibraryFrame>
	);
}

type ResultRow =
	| { key: string; title: string }
	| { key: string; unchanged: UnchangedLibrary }
	| { key: string; library: DeviceLibrary };

/** What the core did with the answer. */
function ChoiceResult({ result: { access, unchanged }, onDone }: { result: SetDeviceAccessOutput; onDone: () => void }) {
	const { t } = useTranslation("common");
	const visible = access.libraries.filter((library) => library.role);
	const rows: ResultRow[] = [
		...(unchanged.length > 0 ? [{ key: "unchanged", title: t("These stay as they were") }] : []),
		...unchanged.map((item) => ({ key: `unchanged:${item.library_id}`, unchanged: item })),
		{ key: "libraries", title: t(visible.length > 0 ? "What it sees now" : "It sees no library now.") },
		...visible.map((library) => ({ key: library.library_id, library })),
	];
	return (
		<>
			<FlatList
				data={rows}
				keyExtractor={(row) => row.key}
				ListHeaderComponent={
					<View className="mb-2">
						<Text accessibilityRole="header" accessibilityLiveRegion="polite" className="text-ink text-lg font-semibold">
							{t("Saved for {{name}}", { name: access.device_name })}
						</Text>
						<Text className="text-ink text-base mt-1">{t(answerMessage(access))}</Text>
					</View>
				}
				renderItem={({ item: row }) => {
					if ("title" in row) return <Text className="text-ink-dull text-sm font-semibold pt-3 pb-1">{row.title}</Text>;
					if ("library" in row) return <LibraryAccessRow library={row.library} />;
					const why = unchangedMessage(row.unchanged, access);
					return (
						<LibraryFrame name={displayName(row.unchanged.library_name, t)}>
							<Text className="text-ink text-sm">{t(why.key, { ...why.values })}</Text>
						</LibraryFrame>
					);
				}}
				ListFooterComponent={
					<View className="pt-1 pb-3">
						<Hint>{t("A device that is off learns of a change when it connects again.")}</Hint>
						<Hint>{t("A device keeps what it already copied, also after its access ends.")}</Hint>
					</View>
				}
			/>
			<View className="pt-3 border-t border-app-line">
				<WideButton label={t("Done")} variant="accent" onPress={onDone} />
			</View>
		</>
	);
}
