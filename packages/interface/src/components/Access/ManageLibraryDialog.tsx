import {Laptop} from '@phosphor-icons/react';
import {Dialog, dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';
import {
	accessProblem,
	libraryDevices,
	type GivenRole,
	type LibraryAccess,
	type LibraryDeviceRow
} from '@wingdrive/ts-client';
import {useQueryClient} from '@tanstack/react-query';
import {useEffect, useRef, useState} from 'react';
import {useForm} from 'react-hook-form';

import {useCoreMutation} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {pairDevice} from '../Devices/pairAgain';
import {openAccessRequest} from './AccessRequestDialog';
import {CompareCode, dayText, DIALOG_CLASS, kindText, NotLoaded, Note, problemText, RoleSelect} from './parts';
import {seenQuestions} from './questionQueue';
import {useAccessRequests, useLibraryAccess} from './useAccess';

/**
 * Opens the way through the update on the computer that will manage a library: what it means,
 * which devices stay and with which role, then the number that the others show.
 */
export function openManageLibrary(libraryId: string, libraryName: string, startWithDevices = false): Promise<void> {
	return dialogManager.create((props: UseDialogProps) => (
		<ManageLibraryDialog {...props} libraryId={libraryId} libraryName={libraryName} startWithDevices={startWithDevices} />
	));
}

function ManageLibraryDialog(
	props: UseDialogProps & {libraryId: string; libraryName: string; startWithDevices: boolean}
) {
	const {t} = useTranslation('dialogs');
	const {id, libraryId} = props;
	const dialog = useDialog(props);
	const form = useForm();
	const queryClient = useQueryClient();
	const query = useLibraryAccess(libraryId);
	const manage = useCoreMutation('access.manage_library');
	const [isChoosing, setChoosing] = useState(props.startWithDevices);
	const [roles, setRoles] = useState<Record<string, GivenRole>>({});
	const content = useRef<HTMLDivElement>(null);

	const access = query.data;
	const library = access?.library_name ?? props.libraryName;
	const step = !access ? 'loading' : access.managed_here ? 'done' : access.manager_name ? 'elsewhere' : isChoosing ? 'devices' : 'why';
	const others = access ? libraryDevices(access, []).filter((device) => !device.this_device) : [];

	// Another computer was named meanwhile and asks here. Two managers of one library would not
	// follow each other, so its question takes the place of this one.
	const claim = useAccessRequests().data?.find(
		({question}) => question.type === 'manager' && question.library_id === libraryId
	);
	const isUndecided = (step === 'why' || step === 'devices') && !manage.isPending;
	useEffect(() => {
		if (!isUndecided || claim?.question.type !== 'manager' || !dialogManager.getState(id)?.open) return;
		seenQuestions.add(`request:${claim.id}`);
		dialogManager.setState(id, {open: false});
		void openAccessRequest(claim, claim.question);
	}, [isUndecided, claim, id]);

	// The next step replaces the button that had the focus.
	const shown = useRef(step);
	useEffect(() => {
		if (shown.current !== step && shown.current !== 'loading') content.current?.focus();
		shown.current = step;
	}, [step]);

	const submit = async () => {
		if (step === 'why') return setChoosing(true);
		if (step !== 'devices' || manage.isPending) return;
		// A device can leave the list, or lose its pairing, while this dialog is open.
		const chosen = others.flatMap(({device_id, paired}) =>
			device_id && paired && roles[device_id] ? [{device_id, role: roles[device_id]}] : []
		);
		try {
			const output = await manage.mutateAsync({library_id: libraryId, devices: chosen, all: false});
			queryClient.setQueryData<LibraryAccess>(['access.library', {library_id: libraryId}], output);
		} catch {
			// The reason is below the list, and the choices stay.
		}
	};

	const pair = async () => {
		// The pairing dialog lies below this one, so this one closes and comes back.
		dialogManager.setState(id, {open: false});
		await pairDevice();
		await openManageLibrary(libraryId, library, true);
	};

	const isOver = step === 'done' || step === 'elsewhere';
	const title =
		step === 'devices'
			? t('access.setup.devicesTitle', {library})
			: step === 'done'
				? t('access.setup.managedHere', {library})
				: t('access.setup.title', {library});
	return (
		<Dialog
			dialog={dialog}
			form={form}
			title={title}
			icon={<Laptop size={20} weight="fill" className="text-symbol shrink-0" />}
			ctaLabel={step === 'why' ? t('access.setup.useThis') : step === 'devices' ? t('access.save') : undefined}
			closeLabel={t(isOver ? 'access.done' : 'access.notNow')}
			onSubmit={form.handleSubmit(submit)}
			formClassName={DIALOG_CLASS}
		>
			<div ref={content} tabIndex={-1} className="text-ink space-y-3 text-sm outline-none">
				{!access && (
					<NotLoaded problem={query.error ? accessProblem(query.error) : null} retry={() => void query.refetch()} />
				)}
				{step === 'why' && (
					<>
						<p>{t('access.setup.why')}</p>
						<p>{t('access.setup.safe')}</p>
						<p>{t('access.setup.pick')}</p>
						<Note tone="warning">{t('access.manageBreaks')}</Note>
					</>
				)}
				{step === 'devices' && (
					<Devices
						devices={others}
						roles={roles}
						isSaving={manage.isPending}
						onChange={setRoles}
						onPair={() => void pair()}
					/>
				)}
				{step === 'devices' && manage.error && (
					<Note tone="warning" role="alert">
						{problemText(accessProblem(manage.error), t)}
					</Note>
				)}
				{step === 'elsewhere' && (
					<p role="status">{t('access.setup.managedElsewhere', {name: access?.manager_name, library})}</p>
				)}
				{step === 'done' && access && <Done access={access} devices={others} />}
			</div>
		</Dialog>
	);
}

function DeviceLine({device}: {device: LibraryDeviceRow}) {
	const {t} = useTranslation('dialogs');
	const since = dayText(device.joined_at);
	const details = [kindText(device.kind, t), since && t('access.setup.since', {date: since})].filter(Boolean);
	return (
		<>
			<p className="truncate font-medium" title={device.name}>
				{device.name}
			</p>
			{details.length > 0 && <p className="text-ink-dull text-xs">{details.join(' · ')}</p>}
		</>
	);
}

function Devices({
	devices,
	roles,
	isSaving,
	onChange,
	onPair
}: {
	devices: LibraryDeviceRow[];
	roles: Record<string, GivenRole>;
	isSaving: boolean;
	onChange(roles: Record<string, GivenRole>): void;
	onPair(): void;
}) {
	const {t} = useTranslation('dialogs');
	const paired = devices.filter((device) => device.paired && device.device_id);
	return (
		<>
			<p>{t('access.setup.devices')}</p>
			{paired.length > 0 && (
				<button
					type="button"
					disabled={isSaving}
					className="border-app-line bg-app-button hover:bg-app-hover focus-visible:ring-accent rounded-md border px-3 py-1.5 text-sm font-medium outline-none focus-visible:ring-2 disabled:opacity-60"
					onClick={() =>
						onChange(Object.fromEntries(paired.map((device) => [device.device_id, roles[device.device_id!] ?? 'editor'])))
					}
				>
					{t('access.allMine')}
				</button>
			)}
			<ul aria-label={t('access.library.devices')} className="border-app-line divide-app-line divide-y rounded-lg border">
				{devices.map((device) => {
					const id = device.device_id;
					return (
						<li key={id ?? device.name} className="flex items-center gap-3 px-3 py-2">
							<div className="min-w-0 flex-1">
								<DeviceLine device={device} />
								{!device.paired && <p className="text-ink-dull text-xs">{t('access.setup.notPaired')}</p>}
							</div>
							{device.paired && id ? (
								<RoleSelect
									allowNone
									label={t('access.setup.roleOf', {name: device.name})}
									value={roles[id] ?? null}
									disabled={isSaving}
									onChange={(role) => {
										const {[id]: _, ...others} = roles;
										onChange(role ? {...others, [id]: role} : others);
									}}
								/>
							) : (
								<button
									type="button"
									disabled={isSaving}
									aria-label={`${t('access.setup.pair')}: ${device.name}`}
									className="border-app-line hover:bg-app-hover focus-visible:ring-accent shrink-0 rounded-md border px-3 py-1 text-sm outline-none focus-visible:ring-2"
									onClick={onPair}
								>
									{t('access.setup.pair')}
								</button>
							)}
						</li>
					);
				})}
			</ul>
			{Object.keys(roles).length === 0 && <p className="text-ink-dull text-xs">{t('access.setup.nobody')}</p>}
			<Note tone="warning">{t('access.manageBreaks')}</Note>
		</>
	);
}

function Done({access, devices}: {access: LibraryAccess; devices: LibraryDeviceRow[]}) {
	const {t} = useTranslation('dialogs');
	const confirmed = devices.filter((device) => device.role);
	return (
		<div role="status" className="space-y-3">
			{confirmed.length === 0 ? (
				<p>{t('access.setup.noDevices')}</p>
			) : (
				<>
					<p>{t('access.setup.next')}</p>
					{access.code && <CompareCode code={access.code} label={t('access.library.code')} />}
					<ul className="border-app-line divide-app-line divide-y rounded-lg border">
						{confirmed.map((device) => (
							<li key={device.device_id ?? device.name} className="flex items-center gap-3 px-3 py-2">
								<div className="min-w-0 flex-1">
									<DeviceLine device={device} />
								</div>
								<span className="shrink-0">{t(`access.roles.${device.role!}`)}</span>
							</li>
						))}
					</ul>
					<p className="text-ink-dull text-xs">{t('access.setup.later')}</p>
				</>
			)}
		</div>
	);
}
