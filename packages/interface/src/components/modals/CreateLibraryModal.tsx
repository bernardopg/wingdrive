import {
	Books,
	CheckCircle,
	CircleNotch,
	FolderOpen,
	Warning
} from '@phosphor-icons/react';
import {
	Button,
	Dialog,
	dialogManager,
	Input,
	Label,
	toast,
	useDialog
} from '@wingdrive/primitives';
import {
	WIRE_METHODS,
	type LibraryCreateInput,
	type LibraryCreateOutput,
	type LibraryOpenInput,
	type LibraryOpenOutput
} from '@wingdrive/ts-client';
import {queryClient} from '@wingdrive/ts-client/hooks';
import {useEffect, useRef, useState} from 'react';
import {useForm} from 'react-hook-form';
import {usePlatform} from '../../contexts/PlatformContext';
import {useWingDriveClient} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';

interface CreateLibraryDialogProps {
	id: number;
	onLibraryCreated?: (libraryId: string) => void;
}

interface CreateLibraryFormData {
	name: string;
	path: string | null;
}

type DialogStep = 'form' | 'creating' | 'success' | 'error';

/**
 * Hook to open the Create Library dialog
 *
 * @example
 * ```tsx
 * const handleNewLibrary = () => {
 *   useCreateLibraryDialog((libraryId) => {
 *     console.log('Created library:', libraryId);
 *   });
 * };
 * ```
 */
export function useCreateLibraryDialog(
	onLibraryCreated?: (libraryId: string) => void
) {
	return dialogManager.create((props: CreateLibraryDialogProps) => (
		<CreateLibraryDialog {...props} onLibraryCreated={onLibraryCreated} />
	));
}

function CreateLibraryDialog(props: CreateLibraryDialogProps) {
	const {t} = useTranslation('dialogs');
	const dialog = useDialog(props);
	const client = useWingDriveClient();
	const platform = usePlatform();

	const [step, setStep] = useState<DialogStep>('form');
	const [errorMessage, setErrorMessage] = useState<string | null>(null);

	const [opening, setOpening] = useState(false);
	const [encrypted, setEncrypted] = useState(false);
	const [password, setPassword] = useState('');
	const [confirmation, setConfirmation] = useState('');
	const [validation, setValidation] = useState('');
	const protectedMode = opening || encrypted;
	const clearSecrets = () => {
		setPassword('');
		setConfirmation('');
		setValidation('');
	};

	// Track unsubscribe function and pending library ID in refs
	const unsubscribeRef = useRef<(() => void) | null>(null);
	const pendingLibraryIdRef = useRef<string | null>(null);
	// IDs from events received before we know the library ID, or 'lost'
	const receivedEventsRef = useRef<string[]>([]);

	const form = useForm<CreateLibraryFormData>({
		defaultValues: {
			name: '',
			path: null
		}
	});

	// Clean up subscription on unmount
	useEffect(() => {
		return () => {
			if (unsubscribeRef.current) {
				unsubscribeRef.current();
				unsubscribeRef.current = null;
			}
		};
	}, []);

	const handleBrowse = async () => {
		if (!platform.openDirectoryPickerDialog) {
			console.error('Directory picker not available on this platform');
			return;
		}

		const selected = await platform.openDirectoryPickerDialog({
			title: t('createLibrary.chooseLocation'),
			multiple: false
		});

		if (selected && typeof selected === 'string') {
			form.setValue('path', selected);
		}
	};

	const onSubmit = form.handleSubmit(async (data) => {
		if (opening && !data.path?.trim()) {
			setValidation(t('createLibrary.folderRequired'));
			return;
		}
		if (protectedMode && !password.trim()) {
			setValidation(t('createLibrary.passwordRequired'));
			return;
		}
		if (encrypted && !opening && password !== confirmation) {
			setValidation(t('createLibrary.mismatch'));
			return;
		}
		if (!opening && !data.name.trim()) {
			form.setError('name', {
				type: 'manual',
				message: t('createLibrary.nameRequired')
			});
			return;
		}

		clearSecrets();
		setStep('creating');
		setErrorMessage(null);
		receivedEventsRef.current = [];

		// Set up event subscription BEFORE making the mutation
		// This ensures we don't miss the LibraryCreated event
		try {
			if (!opening) {
				const unsubscribe = await client.subscribeFiltered(
					{event_types: ['LibraryCreated', 'Refresh']},
					(event) => {
						const id = event === 'Refresh' ? 'lost' : event.LibraryCreated.id;
						// The action answers once the library exists. So with a known ID, lost
						// events can only have hidden the news that this waits for.
						const pending = pendingLibraryIdRef.current;
						if (pending && (id === 'lost' || id === pending)) {
							// Through the manager: nothing else renders this dialog again by now.
							dialogManager.setState(props.id, {open: false});
							if (unsubscribeRef.current) {
								unsubscribeRef.current();
								unsubscribeRef.current = null;
							}
						} else {
							// Buffer the event in case it arrives before mutation resolves
							receivedEventsRef.current.push(id);
						}
					}
				);
				unsubscribeRef.current = unsubscribe;
			}
		} catch (err) {
			console.error('Failed to subscribe to events:', err);
		}

		try {
			// Avoid retaining passwords in the mutation cache.
			const result: LibraryOpenOutput = opening
				? await client.execute<LibraryOpenInput, LibraryOpenOutput>(
						WIRE_METHODS.coreActions['libraries.open'],
						{path: data.path ?? '', password}
					)
				: await client.execute<LibraryCreateInput, LibraryCreateOutput>(
						WIRE_METHODS.coreActions['libraries.create'],
						{
							name: data.name.trim(),
							path: data.path,
							...(encrypted ? {password} : {})
						}
					);

			// Store the library ID we're waiting for
			pendingLibraryIdRef.current = result.library_id;

			// Check if we already received the event (race condition handling)
			const alreadyReceived = receivedEventsRef.current.some(
				(id) => id === 'lost' || id === result.library_id
			);

			// Invalidate the libraries list query to refresh UI
			// Query key format is [query.type, query.input], so we match on the type prefix
			await queryClient.invalidateQueries({queryKey: ['libraries.list']});
			// Also invalidate core.status which includes library list
			await queryClient.invalidateQueries({queryKey: ['core.status']});

			// Switch to the new library
			if (platform.setCurrentLibraryId) {
				// Tauri: Use platform method to sync across all windows
				await platform.setCurrentLibraryId(result.library_id);
			} else {
				// Web fallback: Just update the client
				client.setCurrentLibrary(result.library_id);
			}

			// Call the callback if provided
			if (props.onLibraryCreated) {
				props.onLibraryCreated(result.library_id);
			}

			// Said once at every unlock until the owner chooses, also for a library
			// that an older version created and let share everything.
			if (result.protection?.encrypted_at_rest && !result.protection.sharing_chosen) {
				toast.info(t('createLibrary.sharingOff', {name: result.name}));
			}

			if (opening || alreadyReceived) {
				// Event was already received, close immediately
				dialog.state.open = false;
				if (unsubscribeRef.current) {
					unsubscribeRef.current();
					unsubscribeRef.current = null;
				}
			} else {
				// Show success state while waiting for event
				setStep('success');
				// Dialog will close when LibraryCreated event is received
			}
		} catch (error) {
			setErrorMessage(
				opening
					? t('createLibrary.unlockFailed')
					: error instanceof Error
						? error.message
						: t('createLibrary.createFailed')
			);
			setStep('error');

			// Clean up subscription on error
			if (unsubscribeRef.current) {
				unsubscribeRef.current();
				unsubscribeRef.current = null;
			}
		}
	});

	// Creating state
	if (step === 'creating') {
		return (
			<Dialog
				dialog={dialog}
				form={form}
				title={
					opening
						? t('createLibrary.unlocking')
						: t('createLibrary.creating')
				}
				icon={<Books size={20} weight="fill" />}
				hideButtons
			>
				<div className="flex flex-col items-center justify-center gap-4 py-8">
					<CircleNotch
						className="text-link size-12 animate-spin"
						weight="bold"
					/>
					<div className="text-center">
						<p className="text-ink text-sm font-medium">
							{opening
								? t('createLibrary.unlocking')
								: t('createLibrary.creatingMessage')}
						</p>
						<p className="text-ink-dull mt-1 text-xs">
							{t('createLibrary.mayTakeMoment')}
						</p>
					</div>
				</div>
			</Dialog>
		);
	}

	// Success state - waiting for LibraryCreated event
	if (step === 'success') {
		return (
			<Dialog
				dialog={dialog}
				form={form}
				title={t('createLibrary.created')}
				icon={<Books size={20} weight="fill" />}
				hideButtons
			>
				<div className="flex flex-col items-center justify-center gap-4 py-8">
					<CheckCircle
						className="size-12 text-status-success"
						weight="fill"
					/>
					<div className="text-center">
						<p className="text-ink text-sm font-medium">
							{t('createLibrary.successMessage')}
						</p>
						<p className="text-ink-dull mt-1 text-xs">
							{t('createLibrary.initializing')}
						</p>
					</div>
				</div>
			</Dialog>
		);
	}

	// Error state
	if (step === 'error') {
		return (
			<Dialog
				dialog={dialog}
				form={form}
				title={t('common.error')}
				icon={
					<Warning size={20} weight="fill" className="text-status-error" />
				}
				ctaLabel={t('common.tryAgain')}
				onSubmit={async () => {
					setStep('form');
					setErrorMessage(null);
				}}
				closeLabel={t('common.close')}
				onCancelled={true}
			>
				<div className="flex flex-col items-center justify-center gap-4 py-6">
					<Warning className="size-12 text-status-error" weight="fill" />
					<div className="text-center">
						<p className="text-ink text-sm font-medium">
							{opening
								? t('createLibrary.unlock')
								: t('createLibrary.createFailed')}
						</p>
						<p className="mt-1 text-xs text-status-error">
							{errorMessage}
						</p>
					</div>
				</div>
			</Dialog>
		);
	}

	// Form state (default)
	return (
		<Dialog
			dialog={dialog}
			form={form}
			onSubmit={onSubmit}
			title={
				opening ? t('createLibrary.unlock') : t('createLibrary.title')
			}
			icon={<Books size={20} weight="fill" />}
			description={
				opening
					? t('createLibrary.folderHint')
					: t('createLibrary.description')
			}
			ctaLabel={
				opening ? t('createLibrary.unlock') : t('createLibrary.create')
			}
			closeLabel={t('common.close')}
			onCancelled={true}
			loading={form.formState.isSubmitting}
		>
			<div className="space-y-4">
				{!opening && (
					<div className="space-y-2">
						<Label slug="name">{t('createLibrary.name')}</Label>
						<Input
							{...form.register('name')}
							size="md"
							placeholder={t('createLibrary.namePlaceholder')}
							autoFocus
							className="bg-app-input"
						/>
						{form.formState.errors.name && (
							<p className="text-xs text-status-error">
								{form.formState.errors.name.message}
							</p>
						)}
					</div>
				)}

				<div className="space-y-2">
					<Label>
						{t('createLibrary.locationLabel')}{' '}
						{!opening && (
							<span className="text-ink-faint font-normal">
								{t('common.optional')}
							</span>
						)}
					</Label>
					<div className="relative">
						<Input
							name="path"
							aria-label={t('createLibrary.locationLabel')}
							value={form.watch('path') || ''}
							onChange={(e) =>
								form.setValue('path', e.target.value || null)
							}
							size="md"
							placeholder={
								opening
									? '.winglibrary'
									: t('createLibrary.locationPlaceholder')
							}
							className="bg-app-input pr-12"
						/>
						{platform.openDirectoryPickerDialog && (
							<Button
								type="button"
								variant="gray"
								size="sm"
								onClick={handleBrowse}
								className="absolute top-1/2 right-1.5 -translate-y-1/2"
							>
								<FolderOpen size={16} weight="bold" />
							</Button>
						)}
					</div>
					{!opening && (
						<p className="text-ink-faint text-xs">
							{t('createLibrary.defaultLocationHint')}
						</p>
					)}
				</div>
				{platform.platform === 'tauri' && (
					<>
						{!opening && (
							<label className="flex items-center gap-2 text-sm">
								<input
									type="checkbox"
									name="encrypt"
									checked={encrypted}
									onChange={(event) => {
										clearSecrets();
										setEncrypted(event.target.checked);
									}}
								/>
								{t('createLibrary.encrypt')}
							</label>
						)}
						{protectedMode && (
							<div className="space-y-2">
								<Input
									type="password"
									name="password"
									autoComplete={
										opening
											? 'current-password'
											: 'new-password'
									}
									value={password}
									onChange={(e) =>
										setPassword(e.target.value)
									}
									aria-label={t('createLibrary.password')}
									placeholder={t('createLibrary.password')}
								/>
								{!opening && (
									<Input
										type="password"
										name="confirmation"
										autoComplete="new-password"
										value={confirmation}
										onChange={(e) =>
											setConfirmation(e.target.value)
										}
										aria-label={t(
											'createLibrary.confirmPassword'
										)}
										placeholder={t(
											'createLibrary.confirmPassword'
										)}
									/>
								)}
								{!opening && (
									<p className="text-ink-dull text-xs">
										{t('createLibrary.encryptionHint')}
									</p>
								)}
								{validation && (
									<p
										role="alert"
										className="text-xs text-status-error"
									>
										{validation}
									</p>
								)}
							</div>
						)}
						<button
							className="text-link text-xs"
							type="button"
							onClick={() => {
								clearSecrets();
								form.reset();
								setEncrypted(false);
								setOpening(!opening);
							}}
						>
							{opening
								? t('createLibrary.title')
								: t('createLibrary.unlock')}
						</button>
					</>
				)}
			</div>
		</Dialog>
	);
}
