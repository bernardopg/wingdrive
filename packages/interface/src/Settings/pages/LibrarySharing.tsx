import type {LibraryProtection, SharingPolicy} from '@wingdrive/ts-client';
import {toast} from '@wingdrive/primitives';
import {useQueryClient} from '@tanstack/react-query';
import {useId, useState} from 'react';
import {usePlatform} from '../../contexts/PlatformContext';
import {
	useCoreMutation,
	useCoreQuery,
	useLibraryMutation,
	useWingDriveClient
} from '../../contexts/WingDriveContext';
import {i18n, useTranslation} from '../../i18n';
import {buttonClass, errorMessage, Notice, SettingsRow, SettingsSection} from '../components';
import {LibraryAccessSection} from './LibraryAccessSection';

const POLICIES: {value: SharingPolicy; label: string; hint: string}[] = [
	{value: 'off', label: 'library.sharing.off', hint: 'library.sharing.offHint'},
	{
		value: 'paired_devices',
		label: 'library.sharing.pairedDevices',
		hint: 'library.sharing.pairedDevicesHint'
	},
	{
		value: 'unrestricted',
		label: 'library.sharing.unrestricted',
		hint: 'library.sharing.unrestrictedHint'
	}
];

/**
 * Where the library may send its content, and what its password covers.
 *
 * Encryption on disk and an open library are shown apart, because an encrypted
 * library answers every client of the daemon until it is locked.
 */
export function LibrarySharing({libraryId}: {libraryId: string}) {
	const {t} = useTranslation('settings');
	const group = useId();
	const client = useWingDriveClient();
	const platform = usePlatform();
	const queryClient = useQueryClient();
	const query = useCoreQuery({type: 'libraries.protection', input: {library_id: libraryId}});
	const choose = useLibraryMutation('libraries.set_sharing');
	const lock = useCoreMutation('libraries.lock');
	const [busy, setBusy] = useState(false);

	const protection = Array.isArray(query.data)
		? (query.data as LibraryProtection[]).find((item) => item.library_id === libraryId)
		: undefined;
	if (!protection) return null;

	const save = async (policy: SharingPolicy) => {
		if (busy || libraryId !== client.getCurrentLibraryId()) return;
		setBusy(true);
		try {
			await choose.mutateAsync({policy});
			await query.refetch();
		} catch (error) {
			toast.error(i18n.t('settings:saveFailed', {error: errorMessage(error)}));
		} finally {
			setBusy(false);
		}
	};

	const lockLibrary = async () => {
		if (busy) return;
		setBusy(true);
		try {
			await lock.mutateAsync({library_id: libraryId});
			await queryClient.invalidateQueries({queryKey: ['core.status']});
			const open = await client.execute<{include_stats: boolean}, {id: string}[]>(
				'query:libraries.list',
				{include_stats: false}
			);
			const next = open.find((item) => item.id !== libraryId)?.id;
			if (next && platform.setCurrentLibraryId) await platform.setCurrentLibraryId(next);
			else if (next) client.setCurrentLibrary(next);
			else client.clearCurrentLibrary();
			await queryClient.invalidateQueries({queryKey: ['libraries.list']});
			// With no other library to show, this page stays and says that it is locked.
			if (!next) await query.refetch();
			toast.success(i18n.t('settings:library.sharing.locked', {name: protection.name}));
		} catch (error) {
			toast.error(i18n.t('settings:library.sharing.lockFailed', {error: errorMessage(error)}));
		} finally {
			setBusy(false);
		}
	};

	const unlockHint = !protection.unlocked
		? 'library.sharing.lockedHint'
		: platform.platform === 'web'
			? 'library.sharing.unlockedHintWeb'
			: 'library.sharing.unlockedHint';

	return (
		<>
			<SettingsSection
				title={t('library.sharing.title')}
				description={t('library.sharing.description')}
			>
				{protection.encrypted_at_rest && !protection.sharing_chosen && (
					<div className="p-3">
						<Notice>{t('library.sharing.notChosen')}</Notice>
					</div>
				)}
				<div role="radiogroup" aria-label={t('library.sharing.title')}>
					{POLICIES.map(({value, label, hint}) => (
						<label key={value} className="flex cursor-pointer items-start gap-3 px-3 py-3 sm:px-4">
							<input
								type="radio"
								name={group}
								value={value}
								className="accent-accent mt-1"
								checked={protection.sharing_policy === value}
								disabled={busy || !protection.unlocked}
								onChange={() => void save(value)}
								// The default is already selected, so choosing it has no change event.
								onClick={() => {
									if (!protection.sharing_chosen && protection.sharing_policy === value)
										void save(value);
								}}
							/>
							<span className="min-w-0">
								<span className="text-ink block text-sm font-medium">{t(label)}</span>
								<span className="text-ink-dull mt-0.5 block text-xs leading-relaxed">
									{t(hint)}
								</span>
							</span>
						</label>
					))}
				</div>
			</SettingsSection>
			{/* A locked library answers no question about its devices. */}
			{protection.unlocked && (
				<LibraryAccessSection libraryId={libraryId} policy={protection.sharing_policy} />
			)}
			<SettingsSection title={t('library.sharing.protection')}>
				<SettingsRow
					label={t('library.sharing.atRest')}
					hint={t(
						protection.encrypted_at_rest
							? 'library.sharing.atRestHint'
							: 'library.sharing.notAtRestHint'
					)}
					fixedControl
				>
					<span className="text-ink text-sm">
						{t(protection.encrypted_at_rest ? 'library.sharing.yes' : 'library.sharing.no')}
					</span>
				</SettingsRow>
				{protection.encrypted_at_rest && (
					<SettingsRow
						label={t('library.sharing.unlocked')}
						hint={t(unlockHint)}
						fixedControl
					>
						{protection.unlocked ? (
							<button
								type="button"
								className={`${buttonClass} bg-app-button text-ink`}
								disabled={busy}
								onClick={() => void lockLibrary()}
							>
								{t('library.sharing.lock')}
							</button>
						) : (
							<span className="text-ink text-sm">{t('library.sharing.no')}</span>
						)}
					</SettingsRow>
				)}
			</SettingsSection>
		</>
	);
}
