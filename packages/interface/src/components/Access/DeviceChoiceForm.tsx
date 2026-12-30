import {CheckCircle} from '@phosphor-icons/react';
import {
	accessProblem,
	currentChoice,
	roleSource,
	startsToManage,
	whoCanChange,
	type AccessChoice,
	type DeviceAccess,
	type DeviceLibrary
} from '@wingdrive/ts-client';
import {useEffect, useId, useRef} from 'react';

import {useCoreQuery} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {NotLoaded, Note, problemText, RoleSelect, UnchangedLibraries} from './parts';
import type {DeviceChoiceState} from './useAccess';

/** The larger answers first, as in the design. None is selected before somebody answered. */
const CHOICES = ['everything', 'chosen', 'nothing'] as const satisfies readonly AccessChoice[];

/**
 * The question "What may this device see?" and what came out of it. The dialog around it has the
 * buttons, because the end of a pairing and the page of a device have their own frame.
 */
export function DeviceChoiceForm({
	state,
	name: givenName,
	intro
}: {
	state: DeviceChoiceState;
	name: string;
	/** Why the question is asked now */
	intro: 'choose' | 'paired' | 'asked';
}) {
	const {t} = useTranslation('dialogs');
	const {access, query, saved} = state;
	const group = useId();
	const name = access?.device_name ?? givenName;
	const paired = useCoreQuery({type: 'network.devices.list', input: {connectedOnly: false}}, {retry: false});
	const isOffline = paired.data?.devices.find((device) => device.id === access?.device_id)?.isConnected === false;
	const content = useRef<HTMLDivElement>(null);
	useEffect(() => {
		// Otherwise the first answer gets the focus ring, and "Everything" looks like the usual one. A
		// menu that opened this dialog holds the focus until it is gone, in the next frame.
		const frame = requestAnimationFrame(() => content.current?.focus());
		return () => cancelAnimationFrame(frame);
	}, []);

	if (!access) {
		const isGone = query.data && intro !== 'paired';
		const problem = isGone ? ({kind: 'unpaired'} as const) : query.error ? accessProblem(query.error) : null;
		return <NotLoaded problem={problem} retry={() => void query.refetch()} />;
	}
	if (saved) return <Saved {...saved} name={name} isOffline={isOffline} onChange={state.changeAgain} />;

	const {choice} = state;
	const managed =
		choice === 'everything' || choice === 'chosen'
			? startsToManage(access, choice === 'chosen' ? state.roles : choice)
			: [];
	return (
		<div ref={content} tabIndex={-1} className="text-ink space-y-3 text-sm outline-none">
			<p className="text-ink-dull">{t(`access.device.${intro}`, {name})}</p>
			{access.introduced && currentChoice(access) === null && (
				<Note tone="warning">{t('access.device.introduced', {name})}</Note>
			)}
			{intro === 'choose' && currentChoice(access) === null && (
				<Note>
					<p className="font-medium">{t('access.waiting')}</p>
					<p>{t('access.device.unanswered', {name})}</p>
				</Note>
			)}
			<div
				role="radiogroup"
				aria-label={t('access.question')}
				className="divide-app-line border-app-line divide-y rounded-lg border"
			>
				{CHOICES.map((value) => (
					<div key={value}>
						<label className="flex cursor-pointer items-start gap-3 px-3 py-2.5">
							<input
								type="radio"
								name={group}
								value={value}
								className="accent-accent mt-0.5"
								checked={choice === value}
								disabled={state.isSaving}
								onChange={() => state.setChoice(value)}
							/>
							<span className="min-w-0">
								<span className="block font-medium">{t(`access.${value}`)}</span>
								<span className="text-ink-dull mt-0.5 block text-xs leading-relaxed">
									{t(`access.${value}Hint`)}
								</span>
							</span>
						</label>
						{/* Only for an answer that the command line gave: here "everything" means a device of your own. */}
						{value === 'everything' && choice === 'everything' && state.role === 'viewer' && (
							<div className="px-3 pb-2.5 pl-9">
								<RoleSelect
									label={t('access.device.everythingRole', {name})}
									value={state.role}
									disabled={state.isSaving}
									onChange={state.setRole}
								/>
							</div>
						)}
						{value === 'chosen' && choice === 'chosen' && (
							<div className="space-y-2 px-3 pb-3">
								<Libraries access={access} name={name} state={state} />
								<p className="text-ink-dull text-xs">{t('access.device.everyPairedNote')}</p>
							</div>
						)}
					</div>
				))}
			</div>
			{managed.length > 0 && (
				<Note tone="warning">
					<p>
						{t('access.device.startsManaging', {
							count: managed.length,
							libraries: managed.map((library) => `“${library.library_name}”`).join(', ')
						})}
					</p>
					<p>{t('access.manageBreaks')}</p>
				</Note>
			)}
			{choice !== 'chosen' && access.libraries.some((library) => library.role) && (
				<section aria-label={t('access.device.seesNow', {name})} className="space-y-1.5">
					<h3 className="text-ink-dull text-xs font-semibold">{t('access.device.seesNow', {name})}</h3>
					<LibraryRoles access={access} name={name} />
				</section>
			)}
			<p className="text-ink-dull text-xs">{t('access.device.copies', {name})}</p>
			{isOffline && <p className="text-ink-dull text-xs">{t('access.device.offline', {name})}</p>}
			{state.problem && (
				<Note tone="warning" role="alert">
					{problemText(state.problem, t)}
				</Note>
			)}
		</div>
	);
}

/** Where the role in a library comes from and who can change it, in one line. */
function useLibraryLine(name: string) {
	const {t} = useTranslation('dialogs');
	return (library: DeviceLibrary) => {
		const source = roleSource(library);
		const who = whoCanChange(library);
		return {
			now: source
				? `${t('access.device.now', {role: t(`access.roles.${library.role}`)})} (${t(`access.device.source.${source}`)})`
				: t('access.device.now', {role: t('access.roles.none')}),
			canChange: t(`access.device.canChange.${who.kind}`, {
				name,
				manager: who.kind === 'another_computer' ? who.name : ''
			}),
			isOpen: who.kind === 'this_computer'
		};
	};
}

function Libraries({access, name, state}: {access: DeviceAccess; name: string; state: DeviceChoiceState}) {
	const {t} = useTranslation('dialogs');
	const lineOf = useLibraryLine(name);
	if (access.libraries.length === 0) {
		return <p className="text-ink-dull text-xs">{t('access.device.noLibraries')}</p>;
	}
	return (
		<ul aria-label={t('access.device.libraries')} className="border-app-line divide-app-line divide-y rounded-md border">
			{access.libraries.map((library) => {
				const line = lineOf(library);
				return (
					<li key={library.library_id} className="flex items-center gap-3 px-3 py-2">
						<div className="min-w-0 flex-1">
							<p className="truncate font-medium" title={library.library_name}>
								{library.library_name}
							</p>
							<p className="text-ink-dull text-xs">{line.now}</p>
							{!line.isOpen && <p className="text-ink-dull text-xs">{line.canChange}</p>}
						</div>
						{line.isOpen && (
							<RoleSelect
								allowNone
								everyPaired={!!library.every_paired_device}
								label={t('access.device.roleIn', {name, library: library.library_name})}
								value={state.roles[library.library_id] ?? null}
								disabled={state.isSaving}
								onChange={(role) => state.setLibrary(library.library_id, role)}
							/>
						)}
					</li>
				);
			})}
		</ul>
	);
}

/** What the core gives the device now, library by library. */
function LibraryRoles({access, name}: {access: DeviceAccess; name: string}) {
	const lineOf = useLibraryLine(name);
	return (
		<ul className="border-app-line divide-app-line divide-y rounded-md border">
			{access.libraries.map((library) => {
				const line = lineOf(library);
				return (
					<li key={library.library_id} className="px-3 py-2">
						<p className="truncate font-medium" title={library.library_name}>
							{library.library_name}
						</p>
						<p className="text-ink-dull text-xs">{line.now}</p>
						<p className="text-ink-dull text-xs">{line.canChange}</p>
					</li>
				);
			})}
		</ul>
	);
}

function Saved({
	access,
	unchanged,
	name,
	isOffline,
	onChange
}: NonNullable<DeviceChoiceState['saved']> & {name: string; isOffline: boolean; onChange(): void}) {
	const {t} = useTranslation('dialogs');
	const ref = useRef<HTMLDivElement>(null);
	// The button that had the focus is gone.
	useEffect(() => ref.current?.focus(), []);
	const choice = currentChoice(access);
	const hasAccess = access.libraries.some((library) => library.role);
	const text =
		choice === 'everything'
			? 'access.device.savedEverything'
			: choice === 'nothing'
				? 'access.device.savedNothing'
				: hasAccess
					? 'access.device.savedChosen'
					: 'access.device.savedNone';
	return (
		<div ref={ref} tabIndex={-1} role="status" className="text-ink space-y-3 text-sm outline-none">
			<p className="flex items-start gap-2 font-medium">
				<CheckCircle className="text-status-success mt-0.5 size-4 shrink-0" weight="fill" aria-hidden="true" />
				<span className="min-w-0">{t(text, {name})}</span>
			</p>
			{(hasAccess || choice === 'everything') && access.libraries.length > 0 && (
				<LibraryRoles access={access} name={name} />
			)}
			<UnchangedLibraries libraries={unchanged} />
			<button
				type="button"
				className="text-link focus-visible:ring-accent rounded text-xs underline outline-none focus-visible:ring-2"
				onClick={onChange}
			>
				{t('access.device.change')}
			</button>
			<p className="text-ink-dull text-xs">{t('access.device.copies', {name})}</p>
			{isOffline && <p className="text-ink-dull text-xs">{t('access.device.offline', {name})}</p>}
		</div>
	);
}
