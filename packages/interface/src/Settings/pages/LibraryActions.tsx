import {useRef, useState} from 'react';
import {useCreateLibraryDialog as openCreateLibraryDialog} from '../../components/modals/CreateLibraryModal';
import {useSyncSetupDialog as openSyncSetupDialog} from '../../components/modals/SyncSetupModal';
import {
	useCoreMutation,
	useCoreQuery,
	useWingDriveClient
} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';
import {SettingsSection} from '../components';

export function LibraryActions({active}: {active: string | null}) {
	const {t} = useTranslation('settings');
	const client = useWingDriveClient();
	const libraries = useCoreQuery({
		type: 'libraries.list',
		input: {include_stats: false}
	});
	const remove = useCoreMutation('libraries.delete');
	const deleting = useRef(false);
	const [selected, select] = useState('');
	const [name, setName] = useState('');
	const others = Array.isArray(libraries.data)
		? libraries.data.filter((item) => item.id !== active)
		: [];
	const target = others.find((item) => item.id === selected);
	const confirmed =
		!!target &&
		name.length > 0 &&
		name === target.name &&
		!remove.isPending;
	return (
		<SettingsSection title={t('library.manage')}>
			<div className="text-ink space-y-3 p-4 text-sm">
				<div className="text-accent flex flex-wrap gap-4">
					<button
						type="button"
						onClick={async () => {
							await openCreateLibraryDialog();
							await libraries.refetch();
						}}
					>
						{t('library.createSecure')}
					</button>
					{active && (
						<button
							type="button"
							onClick={async () => {
								await openSyncSetupDialog();
							}}
						>
							{t('library.configureSync')}
						</button>
					)}
				</div>
				{active && others.length > 0 && (
					<details>
						<summary className="cursor-pointer">
							{t('library.remove')}
						</summary>
						<p className="text-ink-dull my-2">
							{t('library.removeHint')}
						</p>
						<select
							className="bg-app w-full rounded-lg p-2"
							aria-label={t('library.remove')}
							value={selected}
							disabled={remove.isPending}
							onChange={(event) => {
								select(event.target.value);
								setName('');
								remove.reset();
							}}
						>
							<option value="">{t('library.choose')}</option>
							{others.map((item) => (
								<option key={item.id} value={item.id}>
									{item.name} ({item.path})
								</option>
							))}
						</select>
						{target && (
							<form
								className="mt-2 flex flex-wrap gap-3"
								onSubmit={async (e) => {
									e.preventDefault();
									if (
										deleting.current ||
										!confirmed ||
										active !==
											client.getCurrentLibraryId() ||
										target.id ===
											client.getCurrentLibraryId()
									)
										return;
									deleting.current = true;
									remove.mutate(
										{
											library_id: target.id,
											delete_data: true
										},
										{
											onSettled: () => {
												deleting.current = false;
											},
											onSuccess: () => {
												select('');
												setName('');
												void libraries.refetch();
											}
										}
									);
								}}
							>
								<input
									className="bg-app min-w-0 flex-1 rounded-lg p-2"
									autoComplete="off"
									aria-label={t('library.confirmName')}
									placeholder={t('library.confirmName')}
									value={name}
									onChange={(e) => setName(e.target.value)}
								/>
								<button
									disabled={!confirmed}
									className="text-status-error disabled:opacity-50"
								>
									{t('library.remove')}
								</button>
								{remove.isError && (
									<p role="alert">
										{t('saveFailed', {
											error: remove.error.message
										})}
									</p>
								)}
							</form>
						)}
					</details>
				)}
			</div>
		</SettingsSection>
	);
}
