import {toast} from '@wingdrive/primitives';
import {
	accessProblem,
	currentChoice,
	libraryDevices,
	needsManager,
	roleSource,
	withLibrary,
	type DeviceAccess,
	type GivenRole,
	type LibraryAccess,
	type LibraryDeviceRow,
	type SharingPolicy,
	type UnchangedLibrary
} from '@wingdrive/ts-client';
import {useQueryClient} from '@tanstack/react-query';
import {useId, useState} from 'react';

import {openManageLibrary} from '../../components/Access/ManageLibraryDialog';
import {
	CompareCode,
	dayText,
	kindText,
	NotLoaded,
	Note,
	problemText,
	RoleSelect,
	UnchangedLibraries
} from '../../components/Access/parts';
import {useDevicesAccess, useLibraryAccess} from '../../components/Access/useAccess';
import {pairDevice} from '../../components/Devices/pairAgain';
import {useCoreMutation} from '../../contexts/WingDriveContext';
import {i18n, useTranslation} from '../../i18n';
import {buttonClass, SettingsRow, SettingsSection, Switch} from '../components';

/**
 * Who may use a library: its manager, the number to compare, the switch for every paired device
 * and the role of each device. The sharing policy stands above all of it, so the section says so
 * and says when the policy keeps everybody out.
 */
export function LibraryAccessSection({libraryId, policy}: {libraryId: string; policy: SharingPolicy}) {
	const {t} = useTranslation('dialogs');
	const switchId = useId();
	const queryClient = useQueryClient();
	const query = useLibraryAccess(libraryId);
	const devices = useDevicesAccess();
	const everyPaired = useCoreMutation('access.set_every_paired_device');
	const manage = useCoreMutation('access.manage_library');
	const choose = useCoreMutation('access.set_device');
	const [unchanged, setUnchanged] = useState<UnchangedLibrary[]>([]);
	const isBusy = everyPaired.isPending || manage.isPending || choose.isPending;

	const access = query.data;
	if (!access) {
		return (
			<SettingsSection title={t('access.library.title')} description={t('access.library.description')}>
				<div className="p-3">
					<NotLoaded problem={query.error ? accessProblem(query.error) : null} retry={() => void query.refetch()} />
				</div>
			</SettingsSection>
		);
	}

	const waits = needsManager(access);
	/** This computer can change it, or becomes the manager with the first change. */
	const canChange = access.managed_here || (!access.manager_name && !waits);
	const rows = libraryDevices(access, devices.data ?? []);
	const others = rows.filter((device) => !device.this_device);
	/** What this computer has in a library that another one manages */
	const isLetIn = access.manager_name && !access.managed_here
		? !!access.every_paired_device || !!rows.find((device) => device.this_device)?.role
		: null;

	const change = async (action: () => Promise<unknown>) => {
		setUnchanged([]);
		try {
			await action();
		} catch (error) {
			toast.error(problemText(accessProblem(error), i18n.getFixedT(null, 'dialogs')));
		}
	};
	const show = (output: LibraryAccess) =>
		queryClient.setQueryData<LibraryAccess>(['access.library', {library_id: libraryId}], output);

	const setEveryPaired = (role: GivenRole | null) =>
		change(async () => show(await everyPaired.mutateAsync({library_id: libraryId, role})));

	const setRole = (device: LibraryDeviceRow, role: GivenRole | null) =>
		change(async () => {
			const known = devices.data?.find(({device_id}) => device_id === device.device_id);
			if (!known) return;
			const before = currentChoice(known);
			if (role && device.joined && before !== 'nothing') {
				// Keeps "everything" for the libraries that come later.
				show(await manage.mutateAsync({library_id: libraryId, devices: [{device_id: known.device_id, role}], all: false}));
				return;
			}
			const output = await choose.mutateAsync({
				device_id: known.device_id,
				choice: withLibrary(known, libraryId, role)
			});
			setUnchanged(output.unchanged.filter(({library_id}) => library_id === libraryId));
			if (before === 'everything') toast.info(i18n.t('dialogs:access.library.nowChosen', {name: device.name}));
			await Promise.all([query.refetch(), devices.refetch()]);
		});

	const role = access.every_paired_device;
	return (
		<SettingsSection title={t('access.library.title')} description={t('access.library.description')}>
			{policy === 'off' && (
				<div className="p-3">
					<Note tone="warning">{t('access.library.policyOff')}</Note>
				</div>
			)}
			<div className="space-y-2 px-3 py-3 sm:px-4">
				<div className="flex flex-wrap items-center justify-between gap-3">
					<div className="min-w-0 flex-1 basis-40">
						<p className="text-ink text-sm font-medium">{t('access.library.manager')}</p>
						<p className="text-ink-dull mt-0.5 text-xs leading-relaxed">
							{access.managed_here
								? t('access.library.managerHere')
								: access.manager_name
									? t('access.library.managerElsewhere', {name: access.manager_name})
									: t(waits ? 'access.library.managerWaits' : 'access.library.managerAlone')}
						</p>
					</div>
					<span className="text-ink text-sm">
						{access.managed_here ? t('access.thisComputer') : (access.manager_name ?? t('access.library.nobodyYet'))}
					</span>
				</div>
				{waits && (
					<div className="flex flex-wrap items-center gap-3">
						<span className="text-ink text-sm font-medium">{t('access.waiting')}</span>
						<button
							type="button"
							className={`${buttonClass} bg-accent text-accent-ink hover:brightness-110`}
							onClick={() => void openManageLibrary(libraryId, access.library_name)}
						>
							{t('access.chooseManager')}
						</button>
					</div>
				)}
				{isLetIn === false && (
					<Note tone="warning">{t('access.library.noAccessHere', {name: access.manager_name})}</Note>
				)}
				{canChange && <Note tone="warning">{t('access.manageBreaks')}</Note>}
			</div>
			{access.code && (
				<SettingsRow label={t('access.library.code')} hint={t('access.library.codeHint')}>
					<CompareCode code={access.code} label={t('access.library.code')} />
				</SettingsRow>
			)}
			<SettingsRow
				label={t('access.everyPaired')}
				hint={t('access.library.everyPairedHint')}
				controlId={switchId}
				fixedControl
			>
				<div className="flex items-center gap-3">
					{role && role !== 'manager' && (
						<RoleSelect
							label={t('access.library.everyPairedRole')}
							value={role}
							disabled={isBusy || !canChange}
							onChange={(next) => void setEveryPaired(next)}
						/>
					)}
					<Switch
						id={switchId}
						checked={!!role}
						disabled={isBusy || !canChange}
						// The smaller role first; "Can edit" is a choice of its own.
						onChange={(isOn) => void setEveryPaired(isOn ? 'viewer' : null)}
					/>
				</div>
			</SettingsRow>
			<div className="space-y-2 px-3 py-3 sm:px-4">
				<h4 className="text-ink text-sm font-medium">{t('access.library.devices')}</h4>
				{others.length === 0 ? (
					<p className="text-ink-dull text-sm">{t('access.library.empty')}</p>
				) : (
					<ul aria-label={t('access.library.devices')} className="border-app-line divide-app-line divide-y rounded-lg border">
						{rows.map((device) => (
							<DeviceRow
								key={device.device_id ?? device.name}
								device={device}
								known={devices.data?.find(({device_id}) => device_id === device.device_id)}
								library={libraryId}
								canChange={canChange}
								isBusy={isBusy}
								onRole={(next) => void setRole(device, next)}
							/>
						))}
					</ul>
				)}
				<UnchangedLibraries libraries={unchanged} />
				<p className="text-ink-dull text-xs">{t('access.library.copies')}</p>
			</div>
		</SettingsSection>
	);
}

function DeviceRow({
	device,
	known,
	library,
	canChange,
	isBusy,
	onRole
}: {
	device: LibraryDeviceRow;
	/** What this computer gives the device, when the two are paired */
	known: DeviceAccess | undefined;
	library: string;
	canChange: boolean;
	isBusy: boolean;
	onRole(role: GivenRole | null): void;
}) {
	const {t} = useTranslation('dialogs');
	const {role} = device;
	const since = dayText(device.joined_at);
	const details = [
		device.this_device ? t('access.thisComputer') : null,
		kindText(device.kind, t),
		since && t('access.setup.since', {date: since})
	].filter(Boolean);
	const here = known?.libraries.find(({library_id}) => library_id === library);
	const isEditable = canChange && !device.this_device && role !== 'manager';
	return (
		<li className="flex items-center gap-3 px-3 py-2 text-sm">
			<div className="min-w-0 flex-1">
				<p className="text-ink truncate font-medium" title={device.name}>
					{device.name}
				</p>
				{details.length > 0 && <p className="text-ink-dull text-xs">{details.join(' · ')}</p>}
				{!device.joined && <p className="text-ink-dull text-xs">{t('access.library.notJoined')}</p>}
				{here?.role && roleSource(here) === 'every_paired_device' && (
					<p className="text-ink-dull text-xs">
						{t('access.library.likeEveryPaired', {role: t(`access.roles.${here.role}`)})}
					</p>
				)}
				{known?.choice === 'nothing' && <p className="text-ink-dull text-xs">{t('access.library.nothingHere')}</p>}
				{isEditable && !device.paired && (
					<p className="text-ink-dull text-xs">
						{t('access.library.notPaired')}{' '}
						<button
							type="button"
							className="text-link focus-visible:ring-accent rounded underline outline-none focus-visible:ring-2"
							onClick={() => void pairDevice()}
						>
							{t('access.setup.pair')}
						</button>
					</p>
				)}
			</div>
			{isEditable && device.paired && device.device_id ? (
				<RoleSelect
					allowNone
					everyPaired={!!here?.every_paired_device}
					label={t('access.setup.roleOf', {name: device.name})}
					value={role ?? null}
					disabled={isBusy}
					onChange={onRole}
				/>
			) : (
				<span className="text-ink shrink-0">{t(`access.roles.${role ?? 'none'}`)}</span>
			)}
		</li>
	);
}
