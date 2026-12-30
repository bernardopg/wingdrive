import { useRef, useState } from "react";
import { useForm, useWatch } from "react-hook-form";
import {
	Folder,
	FolderOpen,
	HardDrive,
	CloudArrowUp,
} from "@phosphor-icons/react";
import {
	Button,
	Input,
	Label,
	Dialog,
	dialogManager,
	useDialog,
	CircleButton,
	TabsRoot,
	TabsList,
	TabsTrigger,
	TabsContent,
	toast,
} from "@wingdrive/primitives";
import type {
	IndexMode,
	LocationAddInput,
	VolumeAddCloudInput,
	CloudServiceType,
	CloudStorageConfig,
	ValidateLocationPathInput,
	RiskLevel,
	ValidationWarning as PathValidationWarning,
	VolumeIndexingSuggestion,
	SidecarKind,
} from "@wingdrive/ts-client";
import { useLibraryMutation, useLibraryQuery, useWingDriveClient } from "../../../contexts/WingDriveContext";
import { usePlatform } from "../../../contexts/PlatformContext";
import clsx from "clsx";
import {useTranslation} from "../../../i18n";

// Import icons
import FolderIcon from "@wingdrive/assets/icons/Folder.webp";
import DriveIcon from "@wingdrive/assets/icons/Drive.webp";
import HDDIcon from "@wingdrive/assets/icons/HDD.webp";
import DriveAmazonS3 from "@wingdrive/assets/icons/Drive-AmazonS3.webp";
import DriveGoogleDrive from "@wingdrive/assets/icons/Drive-GoogleDrive.webp";
import DriveDropbox from "@wingdrive/assets/icons/Drive-Dropbox.webp";
import DriveOneDrive from "@wingdrive/assets/icons/Drive-OneDrive.webp";
import DriveBackBlaze from "@wingdrive/assets/icons/Drive-BackBlaze.webp";
import DrivePCloud from "@wingdrive/assets/icons/Drive-PCloud.webp";
import DriveBox from "@wingdrive/assets/icons/Drive-Box.webp";
import { ThemedIcon } from "../../../components/ThemedIcon";
import { useDerivatives } from "../../../hooks/useDerivatives";
import { useIntegrationConnect } from "../../../hooks/useIntegrationConnect";

type StorageCategory = "local" | "cloud" | "external";
type ModalStep = "category" | "provider" | "local-config" | "cloud-config";
type SettingsTab = "preset" | "jobs";

interface CategoryOption {
	id: StorageCategory;
	label: string;
	description: string;
	icon: string;
}

interface CloudProvider {
	id: CloudServiceType | "r2" | "minio";
	name: string;
	icon: string;
	cloudServiceType: CloudServiceType; // Actual type for API
}

interface JobOption {
	id: string;
	/** Offered only when the daemon can make this. */
	makes: SidecarKind;
	label: string;
	description: string;
	presets: IndexMode[];
	order: number;
}

interface LocalFolderFormData {
	path: string;
	name: string;
	mode: IndexMode;
}

interface CloudFormData {
	display_name: string;
	// S3 fields
	bucket?: string;
	region?: string;
	access_key_id?: string;
	secret_access_key?: string;
	endpoint?: string;
	// OAuth fields
	access_token?: string;
	refresh_token?: string;
	client_id?: string;
	client_secret?: string;
	root?: string;
	// Azure fields
	container?: string;
	account_name?: string;
	account_key?: string;
	// GCS fields
	credential?: string;
}

// Network protocols have no backend yet, so the category is not offered.
const categories: CategoryOption[] = [
	{
		id: "local",
		label: "addStorage.localFolder",
		description: "addStorage.localFolderDescription",
		icon: FolderIcon,
	},
	{
		id: "cloud",
		label: "addStorage.cloudStorage",
		description: "addStorage.cloudStorageDescription",
		icon: DriveIcon,
	},
	{
		id: "external",
		label: "addStorage.externalDrive",
		description: "addStorage.externalDriveDescription",
		icon: HDDIcon,
	},
];

const cloudProviders: CloudProvider[] = [
	{
		id: "s3",
		name: "Amazon S3",
		icon: DriveAmazonS3,
		cloudServiceType: "s3",
	},
	{
		id: "r2",
		name: "Cloudflare R2",
		icon: DriveAmazonS3,
		cloudServiceType: "s3",
	},
	{
		id: "minio",
		name: "MinIO",
		icon: DriveAmazonS3,
		cloudServiceType: "s3",
	},
	{
		id: "b2",
		name: "Backblaze B2",
		icon: DriveBackBlaze,
		cloudServiceType: "b2",
	},
	{
		id: "wasabi",
		name: "Wasabi",
		icon: DriveAmazonS3,
		cloudServiceType: "wasabi",
	},
	{
		id: "spaces",
		name: "DO Spaces",
		icon: DriveAmazonS3,
		cloudServiceType: "spaces",
	},
	{
		id: "gdrive",
		name: "Google Drive",
		icon: DriveGoogleDrive,
		cloudServiceType: "gdrive",
	},
	{
		id: "dropbox",
		name: "Dropbox",
		icon: DriveDropbox,
		cloudServiceType: "dropbox",
	},
	{
		id: "onedrive",
		name: "OneDrive",
		icon: DriveOneDrive,
		cloudServiceType: "onedrive",
	},
	{
		id: "gcs",
		name: "Google Cloud",
		icon: DriveGoogleDrive,
		cloudServiceType: "gcs",
	},
	{
		id: "azblob",
		name: "Azure Blob",
		icon: DriveBox,
		cloudServiceType: "azblob",
	},
	{
		id: "cloud",
		name: "pCloud",
		icon: DrivePCloud,
		cloudServiceType: "cloud",
	},
];

const indexModes: Array<{
	value: IndexMode;
	label: string;
	description: string;
}> = [
	{
		value: "Shallow",
		label: "addLocation.modeShallow",
		description: "addLocation.modeShallowDescription",
	},
	{
		value: "Content",
		label: "addLocation.modeContent",
		description: "addLocation.modeContentDescription",
	},
	{
		value: "Deep",
		label: "addLocation.modeDeep",
		description: "addLocation.modeDeepDescription",
	},
];

interface StorageDialogProps {
	dialog: ReturnType<typeof useDialog>;
	form: any;
	title: string;
	icon: React.ReactNode;
	description: React.ReactNode;
	onSubmit?: any;
	ctaLabel?: string;
	ctaDanger?: boolean;
	submitDisabled?: boolean;
	loading?: boolean;
	showBackButton?: boolean;
	onBack?: () => void;
	hideButtons?: boolean;
	children: React.ReactNode;
}

function StorageDialog({
	dialog,
	form,
	title,
	icon,
	description,
	onSubmit,
	ctaLabel,
	ctaDanger,
	submitDisabled,
	loading,
	showBackButton,
	onBack,
	hideButtons,
	children,
}: StorageDialogProps) {
	const {t} = useTranslation('explorer');
	return (
		<Dialog
			dialog={dialog}
			form={form}
			onSubmit={onSubmit}
			title={title}
			icon={icon}
			description={description}
			ctaLabel={ctaLabel}
			ctaDanger={ctaDanger}
			submitDisabled={submitDisabled}
			onCancelled={true}
			loading={loading}
			formClassName="!min-w-[480px] !max-w-[480px] max-h-[80vh] flex flex-col"
			hideButtons={hideButtons}
			buttonsSideContent={
				showBackButton ? (
					<Button variant="gray" size="sm" onClick={onBack}>
						{t('actions.back')}
					</Button>
				) : undefined
			}
		>
			{children}
		</Dialog>
	);
}

const jobOptions: JobOption[] = [
	{
		id: "thumbnail",
		makes: "thumb",
		label: "addLocation.generateThumbnails",
		description: "addLocation.generateThumbnailsDescription",
		presets: ["Content", "Deep"],
		order: 1,
	},
	{
		id: "thumbstrip",
		makes: "thumbstrip",
		label: "addLocation.generateThumbstrips",
		description: "addLocation.generateThumbstripsDescription",
		presets: ["Deep"],
		order: 2,
	},
	{
		id: "proxy",
		makes: "proxy",
		label: "addLocation.generateProxies",
		description: "addLocation.generateProxiesDescription",
		presets: [],
		order: 3,
	},
	{
		id: "speech_to_text",
		makes: "transcript",
		label: "addLocation.speechToText",
		description: "addLocation.speechToTextDescription",
		presets: [],
		order: 4,
	},
];

/** Last segment of a path, for either separator and with or without a trailing one. */
function folderNameOf(path: string): string {
	return path.split(/[\\/]/).filter(Boolean).pop() ?? "";
}

export function useAddStorageDialog(
	onStorageAdded?: (wdPath: any) => void,
	initialPath?: string,
) {
	return dialogManager.create((props) => (
		<AddStorageDialog
			{...props}
			onStorageAdded={onStorageAdded}
			initialPath={initialPath}
		/>
	));
}

function AddStorageDialog(props: {
	id: number;
	onStorageAdded?: (wdPath: any) => void;
	initialPath?: string;
}) {
	const {t} = useTranslation('explorer');
	const dialog = useDialog(props);
	const platform = usePlatform();

	// Derive initial folder name from path
	const initialFolderName = props.initialPath ? folderNameOf(props.initialPath) : "";

	const [step, setStep] = useState<ModalStep>(
		props.initialPath ? "local-config" : "category",
	);
	const [selectedCategory, setSelectedCategory] =
		useState<StorageCategory | null>(props.initialPath ? "local" : null);
	const [selectedProvider, setSelectedProvider] =
		useState<CloudProvider | null>(null);
	const [tab, setTab] = useState<SettingsTab>("preset");
	const [validationResult, setValidationResult] = useState<{
		riskLevel: RiskLevel;
		warnings: PathValidationWarning[];
		suggestion: VolumeIndexingSuggestion | null;
	} | null>(null);


	const client = useWingDriveClient();
	const addLocation = useLibraryMutation("locations.add");
	const addCloudVolume = useLibraryMutation("volumes.add_cloud");
	// The connection of the volume already created by this dialog, so that only the
	// location is retried when adding it fails.
	const createdCloudVolume = useRef<string | null>(null);
	// Why the last attempt failed. Kept out of the form state: a form error disables
	// the submit button until a field changes, which made a retry impossible.
	const [localError, setLocalError] = useState<string | null>(null);
	const [cloudError, setCloudError] = useState<string | null>(null);
	const trackVolume = useLibraryMutation("volumes.track");
	const indexVolume = useLibraryMutation("volumes.index");
	const { data: suggestedLocations } = useLibraryQuery({
		type: "locations.suggested",
		input: null,
	});
	const { data: volumesData } = useLibraryQuery({
		type: "volumes.list",
		input: { filter: "UntrackedOnly" },
	});

	const volumes = volumesData?.volumes || [];

	const localForm = useForm<LocalFolderFormData>({
		defaultValues: {
			path: props.initialPath || "",
			name: initialFolderName,
			mode: "Deep",
		},
	});

	const cloudForm = useForm<CloudFormData>({
		defaultValues: {
			display_name: "",
		},
	});

	const { makes } = useDerivatives();

	// Dummy form for non-form dialogs (to satisfy Dialog component)
	const dummyForm = useForm();

	// Subscribe to the local form's `path` field so the picker step's
	// Continue button reacts as the user types into the input.
	const localPathTyped =
		useWatch({ control: localForm.control, name: "path" }) || "";

	// Update selected jobs when preset mode changes
	const currentMode = localForm.watch("mode");
	const [selectedJobs, setSelectedJobs] = useState<Set<string>>(
		new Set(
			jobOptions
				.filter((j) => j.presets.includes("Deep"))
				.map((j) => j.id),
		),
	);

	// Sync selected jobs with preset when mode changes
	const handleModeChange = (mode: IndexMode) => {
		localForm.setValue("mode", mode);
		const presetJobs = jobOptions.filter((j) => j.presets.includes(mode));
		setSelectedJobs(new Set(presetJobs.map((j) => j.id)));
	};

	const toggleJob = (jobId: string) => {
		setSelectedJobs((prev) => {
			const next = new Set(prev);
			if (next.has(jobId)) {
				next.delete(jobId);
			} else {
				next.add(jobId);
			}
			return next;
		});
	};

	const handleCategorySelect = (category: StorageCategory) => {
		setSelectedCategory(category);
		setStep("provider");
	};

	const handleProviderSelect = (provider: CloudProvider) => {
		setSelectedProvider(provider);
		setStep("cloud-config");
	};

	const handleBack = () => {
		if (step === "cloud-config") {
			setStep("provider");
			setSelectedProvider(null);
		} else if (step === "local-config") {
			setStep("provider");
			localForm.setValue("path", "");
			localForm.setValue("name", "");
			// A warning belongs to the path it was raised for.
			setValidationResult(null);
		} else {
			setStep("category");
			setSelectedCategory(null);
			setSelectedProvider(null);
		}
	};

	const handleBrowse = async () => {
		if (!platform.openDirectoryPickerDialog) {
			console.error("Directory picker not available on this platform");
			return;
		}

		const selected = await platform.openDirectoryPickerDialog({
			title: t("addLocation.chooseFolder"),
			multiple: false,
		});

		if (selected && typeof selected === "string") {
			localForm.setValue("path", selected);
			localForm.setValue("name", folderNameOf(selected));
			setValidationResult(null);
			setStep("local-config");
		}
	};

	const handleSelectSuggested = (path: string, name: string) => {
		localForm.setValue("path", path);
		localForm.setValue("name", name);
		setValidationResult(null);
		setStep("local-config");
	};

	const onSubmitManualPath = localForm.handleSubmit((data) => {
		const path = (data.path || "").trim();
		if (!path) return;
		if (!data.name) {
			localForm.setValue("name", folderNameOf(path) || path);
		}
		setValidationResult(null);
		setStep("local-config");
	});

	const handleVolumeSelect = async (volume: any) => {
		try {
			// Step 1: Track the volume
			await trackVolume.mutateAsync({
				fingerprint: volume.fingerprint,
				display_name: volume.display_name || volume.name,
			});

			// Step 2: Create a location for the volume's mount point
			const locationInput: LocationAddInput = {
				path: {
					Physical: {
						device_slug: "local",
						path: volume.mount_point || "/",
					},
				},
				name: volume.display_name || volume.name,
				mode: "Deep",
				job_policies: {},
			};

			const locationResult = await addLocation.mutateAsync(locationInput);
			dialog.state.open = false;

			if (locationResult?.path && props.onStorageAdded) {
				props.onStorageAdded(locationResult.path);
			}
		} catch (error) {
			console.error("Failed to track volume and add location:", error);
			toast.error({
				title: t("errors.failedToAddLocation"),
				body: error instanceof Error ? error.message : String(error),
			});
		}
	};

	const onSubmitLocal = localForm.handleSubmit(async (data) => {
		setLocalError(null);
		// Validate path first
		const validateInput: ValidateLocationPathInput = {
			path: {
				Physical: {
					device_slug: "local",
					path: data.path,
				},
			},
		};

		let validation: { risk_level: RiskLevel; warnings: PathValidationWarning[]; suggested_alternative: VolumeIndexingSuggestion | null } | undefined;
		try {
			validation = await client.execute("query:locations.validate_path", validateInput) as any;
		} catch (error) {
			console.error("Failed to validate path:", error);
			// Continue anyway if validation fails
		}

		// Show warning if path is risky (but don't block submission if user already saw it)
		if (validation && (validation.risk_level === "medium" || validation.risk_level === "high") && !validationResult) {
			setValidationResult({
				riskLevel: validation.risk_level,
				warnings: validation.warnings,
				suggestion: validation.suggested_alternative || null,
			});
			// Don't submit yet - let user review the warning
			return;
		}

		// Path is safe or user proceeding anyway - clear validation and add location
		if (validationResult) {
			setValidationResult(null);
		}
		const job_policies: any = {};
		selectedJobs.forEach((jobId) => {
			job_policies[jobId] = { enabled: true };
		});

		const input: LocationAddInput = {
			path: {
				Physical: {
					device_slug: "local",
					path: data.path,
				},
			},
			name: data.name || null,
			mode: data.mode,
			job_policies,
		};

		try {
			const result = await addLocation.mutateAsync(input);
			dialog.state.open = false;

			if (result?.path && props.onStorageAdded) {
				props.onStorageAdded(result.path);
			}
		} catch (error) {
			console.error("Failed to add location:", error);
			setLocalError(
					error instanceof Error
						? error.message
						: t("errors.failedToAddLocation"),
			);
		}
	});

	const onSubmitCloud = cloudForm.handleSubmit(async (data) => {
		if (!selectedProvider) return;
		setCloudError(null);

		let config: CloudStorageConfig;
		const provider = selectedProvider;

		// Build config based on provider type
		if (
			provider.cloudServiceType === "s3" ||
			provider.cloudServiceType === "b2" ||
			provider.cloudServiceType === "wasabi" ||
			provider.cloudServiceType === "spaces"
		) {
			config = {
				type: "S3",
				bucket: data.bucket!,
				region: data.region!,
				access_key_id: data.access_key_id!,
				secret_access_key: data.secret_access_key!,
				endpoint: data.endpoint || null,
			};
		} else if (
			provider.cloudServiceType === "gdrive" ||
			provider.cloudServiceType === "dropbox" ||
			provider.cloudServiceType === "onedrive"
		) {
			const configType =
				provider.cloudServiceType === "gdrive"
					? "GoogleDrive"
					: provider.cloudServiceType === "dropbox"
						? "Dropbox"
						: "OneDrive";
			config = {
				type: configType as any,
				root: data.root || null,
				access_token: data.access_token!,
				refresh_token: data.refresh_token!,
				client_id: data.client_id!,
				client_secret: data.client_secret!,
			};
		} else if (provider.cloudServiceType === "azblob") {
			config = {
				type: "AzureBlob",
				container: data.container!,
				endpoint: data.endpoint || null,
				account_name: data.account_name!,
				account_key: data.account_key!,
			};
		} else if (provider.cloudServiceType === "gcs") {
			config = {
				type: "GoogleCloudStorage",
				bucket: data.bucket!,
				root: data.root || null,
				endpoint: data.endpoint || null,
				credential: data.credential!,
			};
		} else {
			throw new Error("Unsupported cloud provider");
		}

		const volumeInput: VolumeAddCloudInput = {
			service: provider.cloudServiceType,
			display_name: data.display_name,
			config,
		};

		try {
			// Step 1: Add the cloud volume. A retry after the location failed must not
			// create the same volume a second time.
			const volumeKey = JSON.stringify(volumeInput);
			if (createdCloudVolume.current !== volumeKey) {
				await addCloudVolume.mutateAsync(volumeInput);
				createdCloudVolume.current = volumeKey;
			}

			// Determine the cloud identifier based on provider type
			let cloudIdentifier: string;
			if (
				provider.cloudServiceType === "s3" ||
				provider.cloudServiceType === "b2" ||
				provider.cloudServiceType === "wasabi" ||
				provider.cloudServiceType === "spaces"
			) {
				cloudIdentifier = data.bucket!;
			} else if (provider.cloudServiceType === "azblob") {
				cloudIdentifier = data.container!;
			} else if (provider.cloudServiceType === "gcs") {
				cloudIdentifier = data.bucket!;
			} else if (
				provider.cloudServiceType === "gdrive" ||
				provider.cloudServiceType === "dropbox" ||
				provider.cloudServiceType === "onedrive"
			) {
				cloudIdentifier = data.root || "root";
			} else {
				cloudIdentifier = "root";
			}

			// Step 2: Create a location for the cloud volume so it gets indexed
			const locationInput: LocationAddInput = {
				path: {
					Cloud: {
						service: provider.cloudServiceType,
						identifier: cloudIdentifier,
						path: "",
					},
				},
				name: data.display_name,
				mode: "Deep",
				job_policies: {},
			};

			const locationResult = await addLocation.mutateAsync(locationInput);
			dialog.state.open = false;

			if (locationResult?.path && props.onStorageAdded) {
				props.onStorageAdded(locationResult.path);
			}
		} catch (error) {
			console.error("Failed to add cloud storage:", error);
			setCloudError(
					error instanceof Error
						? error.message
						: t("errors.failedToAddCloudStorage"),
			);
		}
	});

	const handleUseVolumeIndexing = async () => {
		if (!validationResult?.suggestion) return;
		setLocalError(null);

		try {
			await indexVolume.mutateAsync({
				fingerprint: validationResult.suggestion.volume_fingerprint,
				scope: "Recursive",
			});

			// Clear validation and close dialog
			setValidationResult(null);
			dialog.state.open = false;

		} catch (error) {
			console.error("Failed to index volume:", error);
			setLocalError(
					error instanceof Error
						? error.message
						: t("errors.failedToIndexVolume"),
			);
		}
	};

	// Render category selection
	if (step === "category") {
		return (
			<StorageDialog
				dialog={dialog}
				form={dummyForm}
				title={t("addStorage.title")}
				icon={<CloudArrowUp size={20} weight="fill" />}
				description={t("addStorage.description")}
				hideButtons={true}
			>
				<div className="grid grid-cols-2 gap-3">
					{categories.map((category) => (
						<button
							key={category.id}
							type="button"
							onClick={() => handleCategorySelect(category.id)}
							className={clsx(
								"flex flex-col items-center gap-3 rounded-lg border p-6",
								"transition-all hover:scale-[1.02]",
								"border-app-line bg-app-box hover:bg-app-hover hover:border-accent/50",
							)}
						>
							<ThemedIcon
								src={category.icon}
								className="size-12"
								alt=""
							/>
							<div className="text-center">
								<div className="text-sm font-medium text-ink">
									{t(category.label)}
								</div>
								<div className="mt-1 text-xs text-ink-faint">
									{t(category.description)}
								</div>
							</div>
						</button>
					))}
				</div>
			</StorageDialog>
		);
	}

	// Render provider selection for cloud
	if (step === "provider" && selectedCategory === "cloud") {
		return (
			<StorageDialog
				dialog={dialog}
				form={dummyForm}
				title={t("addStorage.selectCloudProvider")}
				icon={<CloudArrowUp size={20} weight="fill" />}
				description={t("addStorage.chooseCloudStorage")}
				hideButtons={true}
				showBackButton={true}
				onBack={handleBack}
			>
				<div className="grid grid-cols-3 gap-3 max-h-[400px] overflow-y-auto pr-1">
					{cloudProviders.map((provider) => (
						<button
							key={provider.id}
							type="button"
							onClick={() => handleProviderSelect(provider)}
							className={clsx(
								"flex flex-col items-center gap-2 rounded-lg border p-4",
								"transition-all hover:scale-[1.02]",
								"border-app-line bg-app-box hover:bg-app-hover hover:border-accent/50",
							)}
						>
							<ThemedIcon
								src={provider.icon}
								className="size-10"
								alt=""
							/>
							<div className="text-xs font-medium text-ink text-center">
								{provider.name}
							</div>
						</button>
					))}
				</div>
			</StorageDialog>
		);
	}

	// Render provider selection for external
	if (step === "provider" && selectedCategory === "external") {
		return (
			<StorageDialog
				dialog={dialog}
				form={dummyForm}
				title={t("addStorage.trackExternalDrive")}
				icon={<HardDrive size={20} weight="fill" />}
				description={t("addStorage.selectConnectedDrive")}
				hideButtons={true}
				showBackButton={true}
				onBack={handleBack}
			>
				<div className="space-y-3">
					{volumes && volumes.length > 0 ? (
						<div className="space-y-2 max-h-[400px] overflow-y-auto pr-1">
							{volumes.map((volume) => (
								<button
									key={volume.fingerprint}
									type="button"
									onClick={() => handleVolumeSelect(volume)}
									className={clsx(
										"w-full flex items-center gap-3 rounded-lg border p-3 text-left",
										"transition-all hover:scale-[1.01]",
										"border-app-line bg-app-box hover:bg-app-hover hover:border-accent/50",
									)}
								>
									<ThemedIcon
										src={HDDIcon}
										className="size-8"
										alt=""
									/>
									<div className="flex-1 min-w-0">
										<div className="text-sm font-medium text-ink truncate">
											{volume.display_name || volume.name}
										</div>
										<div className="text-xs text-ink-faint">
											{volume.mount_point} •{" "}
											{typeof volume.file_system === 'string' ? volume.file_system : (volume.file_system as any)?.Other ?? t('general.unknown')}
										</div>
									</div>
									<div className="text-xs text-ink-dull">
										{volume.total_capacity
											? (
													volume.total_capacity / 1e9
												).toFixed(0)
											: "?"}{" "}
										GB
									</div>
								</button>
							))}
						</div>
					) : (
						<div className="rounded-lg bg-app-box border border-app-line p-6 text-center">
							<p className="text-sm text-ink-dull">
								{t('addStorage.noUntrackedDrives')}
							</p>
						</div>
					)}
				</div>
			</StorageDialog>
		);
	}

	// Render local folder configuration (browse + suggested + settings)
	if (step === "provider" && selectedCategory === "local") {
		return (
			<StorageDialog
				dialog={dialog}
				form={localForm}
				onSubmit={onSubmitManualPath}
				title={t("addStorage.addLocalFolder")}
				icon={<Folder size={20} weight="fill" />}
				description={t("addLocation.description")}
				ctaLabel={t("addStorage.continue")}
				submitDisabled={!localPathTyped.trim()}
				showBackButton={true}
				onBack={handleBack}
			>
				<div className="space-y-4 flex flex-col">
					<div className="space-y-2">
						<Label>{t("addLocation.browse")}</Label>
						<div className="relative">
							<Input
								value={localPathTyped}
								onChange={(e) =>
									localForm.setValue("path", e.target.value, {
										shouldValidate: true,
										shouldDirty: true,
									})
								}
								placeholder={t("addStorage.folderPathPlaceholder")}
								size="lg"
								className="pr-14"
							/>
							<CircleButton
								icon={FolderOpen}
								onClick={handleBrowse}
								title={t("addLocation.chooseFolder")}
								className="absolute right-2 top-1/2 -translate-y-1/2"
							/>
						</div>
					</div>

					{suggestedLocations &&
						suggestedLocations.locations.length > 0 && (
							<div className="space-y-2">
								<Label>{t("addLocation.suggestedLocations")}</Label>
								<div className="grid grid-cols-2 gap-2 max-h-[280px] overflow-y-auto pr-1">
									{suggestedLocations.locations.map((loc) => (
										<button
											key={loc.path}
											type="button"
											onClick={() =>
												handleSelectSuggested(
													loc.path,
													loc.name,
												)
											}
											className="flex items-center gap-3 rounded-lg border border-app-line bg-app-box p-3 text-left transition-all hover:bg-app-hover hover:border-accent/50 h-fit"
										>
											<Folder
												className="size-5 shrink-0 text-link"
												weight="fill"
											/>
											<div className="min-w-0 flex-1">
												<div className="text-sm font-medium text-ink truncate">
													{loc.name}
												</div>
												<div className="text-xs text-ink-faint truncate">
													{loc.path}
												</div>
											</div>
										</button>
									))}
								</div>
							</div>
						)}
				</div>
			</StorageDialog>
		);
	}

	// Render local folder settings (after path selected)
	if (step === "local-config") {
		return (
			<StorageDialog
				dialog={dialog}
				form={localForm}
				onSubmit={onSubmitLocal}
				title={t("addStorage.configureLocation")}
				icon={<Folder size={20} weight="fill" />}
				description={localForm.watch("path")}
				ctaLabel={validationResult ? t("addStorage.proceedAnyway") : t("addLocation.title")}
				ctaDanger={!!validationResult}
				loading={addLocation.isPending}
				showBackButton={true}
				onBack={handleBack}
			>
				<div className="space-y-4">
					{/* Validation Warning Card */}
					{validationResult && (
						<div className={clsx(
							"rounded-lg border p-4 space-y-3",
							validationResult.riskLevel === "high"
								? "bg-status-error/10 border-status-error/30"
								: "bg-status-warning/10 border-status-warning/30"
						)}>
							<div className="flex items-start gap-2">
								<span className="text-lg">
									{validationResult.riskLevel === "high" ? "⚠️" : "⚡"}
								</span>
								<div className="flex-1 space-y-2">
									<p className="text-sm font-medium text-ink">
										{validationResult.riskLevel === "high"
							? t("addStorage.highRiskPath")
							: t("addStorage.warning")}
									</p>
									{validationResult.warnings.map((warning, i) => (
										<div key={i} className="space-y-1">
											<p className="text-xs text-ink-dull">{warning.message}</p>
											{warning.suggestion && (
												<p className="text-xs text-ink-faint italic">
													💡 {warning.suggestion}
												</p>
											)}
										</div>
									))}

									{validationResult.suggestion && (
										<div className="mt-3 pt-3 border-t border-app-line/50">
											<p className="text-xs font-medium text-ink mb-2">
												{t('addStorage.alternativeSuggestion')}
											</p>
											<p className="text-xs text-ink-dull mb-2">
												{validationResult.suggestion.message}
											</p>
											<Button
												onClick={handleUseVolumeIndexing}
												variant="accent"
												size="sm"
												className="w-full"
											>
												{t("addStorage.indexVolume", { name: validationResult.suggestion.volume_name })}
											</Button>
										</div>
									)}
								</div>
							</div>
						</div>
					)}

					<div className="space-y-2">
						<Label slug="name">{t("addLocation.displayName")}</Label>
						<Input
							{...localForm.register("name")}
							size="md"
							placeholder={t("addLocation.myDocuments")}
							className="bg-app-input"
						/>
					</div>

					<TabsRoot
						value={tab}
						onValueChange={(v) => setTab(v as SettingsTab)}
					>
						<TabsList>
							<TabsTrigger value="preset">{t("addLocation.preset")}</TabsTrigger>
							<TabsTrigger value="jobs">
								{selectedJobs.size > 0 ? t("addLocation.jobsCount", {count: selectedJobs.size}) : t("addLocation.jobs")}
							</TabsTrigger>
						</TabsList>

						<TabsContent value="preset" className="pt-3">
							<div className="space-y-2 max-h-[280px] overflow-y-auto pr-1">
								<Label>{t("addLocation.indexingMode")}</Label>
								<div className="grid grid-cols-3 gap-2">
									{indexModes.map((mode) => {
										const isSelected =
											currentMode === mode.value;
										return (
											<button
												key={mode.value}
												type="button"
												onClick={() =>
													handleModeChange(mode.value)
												}
												className={clsx(
													"rounded-lg border p-3 text-left transition-all",
													isSelected
														? "border-accent bg-accent/5 ring-1 ring-accent"
														: "border-app-line bg-app-box hover:bg-app-hover",
												)}
											>
												<div className="text-xs font-medium text-ink">
													{t(mode.label)}
												</div>
												<div className="mt-1 text-[11px] leading-tight text-ink-faint">
													{t(mode.description)}
												</div>
											</button>
										);
									})}
								</div>
							</div>
						</TabsContent>

						<TabsContent value="jobs" className="pt-3">
							<div className="space-y-3 max-h-[280px] overflow-y-auto pr-1">
								<p className="text-xs text-ink-faint">
								{t("addLocation.jobsDescription")}
								</p>
								<div className="grid grid-cols-2 gap-2">
									{jobOptions.filter((job) => makes(job.makes)).map((job) => {
										const isSelected = selectedJobs.has(
											job.id,
										);
										return (
											<button
												key={job.id}
												type="button"
												onClick={() =>
													toggleJob(job.id)
												}
												className={clsx(
													"flex items-start gap-2 rounded-lg border p-3 text-left transition-all",
													isSelected
														? "border-accent bg-accent/5 ring-1 ring-accent"
														: "border-app-line bg-app-box hover:bg-app-hover",
												)}
											>
												<div className="flex-1 min-w-0">
													<div className="text-xs font-medium text-ink">
														{t(job.label)}
													</div>
													<div className="text-[11px] text-ink-faint mt-1 leading-tight">
														{t(job.description)}
													</div>
												</div>
											</button>
										);
									})}
								</div>
							</div>
						</TabsContent>
					</TabsRoot>

					{localError && (
						<p className="text-xs text-status-error">
							{localError}
						</p>
					)}
				</div>
			</StorageDialog>
		);
	}

	// Google Drive and OneDrive sign in through the browser instead of a token form.
	if (
		step === "cloud-config" &&
		(selectedProvider?.cloudServiceType === "gdrive" || selectedProvider?.cloudServiceType === "onedrive")
	) {
		const service = selectedProvider.cloudServiceType;
		return (
			<StorageDialog
				dialog={dialog}
				form={dummyForm}
				title={t("addStorage.addProvider", {name: selectedProvider.name})}
				icon={<ThemedIcon src={selectedProvider.icon} className="size-5" alt="" />}
				description={t(service === "gdrive" ? "addStorage.googleDescription" : "addStorage.oneDriveDescription")}
				hideButtons={true}
				showBackButton={true}
				onBack={handleBack}
			>
				<CloudSignInStep
					provider={service === "gdrive" ? "google" : "microsoft"}
					onConnected={(identifier) => {
						dialog.state.open = false;
						props.onStorageAdded?.({Cloud: {service, identifier, path: ""}});
					}}
				/>
			</StorageDialog>
		);
	}

	// Render cloud configuration form
	if (step === "cloud-config" && selectedProvider) {
		const provider = selectedProvider;
		const isS3Type =
			provider.cloudServiceType === "s3" ||
			provider.cloudServiceType === "b2" ||
			provider.cloudServiceType === "wasabi" ||
			provider.cloudServiceType === "spaces";
		const isOAuthType =
			provider.cloudServiceType === "gdrive" ||
			provider.cloudServiceType === "dropbox" ||
			provider.cloudServiceType === "onedrive";
		const isAzureType = provider.cloudServiceType === "azblob";
		const isGCSType = provider.cloudServiceType === "gcs";

		return (
			<StorageDialog
				dialog={dialog}
				form={cloudForm}
				onSubmit={onSubmitCloud}
				title={t("addStorage.addProvider", {name: provider.name})}
				icon={<ThemedIcon src={provider.icon} className="size-5" alt="" />}
				description={t("addStorage.configureCloudConnection")}
				ctaLabel={t("addStorage.title")}
				loading={addCloudVolume.isPending}
				showBackButton={true}
				onBack={handleBack}
			>
				<div className="space-y-4 h-full overflow-y-auto pr-1">
					<div className="space-y-2">
						<Label>{t("addLocation.displayName")}</Label>
						<Input
							{...cloudForm.register("display_name")}
							size="md"
							placeholder={t("addStorage.myProvider", {name: provider.name})}
							className="bg-app-input"
						/>
					</div>

					{isS3Type && (
						<>
							<div className="space-y-2">
								<Label>{t("addStorage.bucket")}</Label>
								<Input
									{...cloudForm.register("bucket")}
									size="md"
									placeholder="my-bucket"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.region")}</Label>
								<Input
									{...cloudForm.register("region")}
									size="md"
									placeholder="us-west-2"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.accessKeyId")}</Label>
								<Input
									{...cloudForm.register("access_key_id")}
									size="md"
									placeholder="AKIA..."
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.secretAccessKey")}</Label>
								<Input
									{...cloudForm.register("secret_access_key")}
									type="password"
									size="md"
									placeholder="••••••••••••••••••"
									className="bg-app-input"
								/>
							</div>
							{(provider.id === "r2" ||
								provider.id === "minio" ||
								provider.id === "wasabi" ||
								provider.id === "spaces") && (
								<div className="space-y-2">
									<Label>
						{t('addStorage.endpoint')}
						{provider.id === "r2" &&
											t('addStorage.endpointExampleR2')}
										{provider.id === "minio" &&
											t('addStorage.endpointExampleMinio')}
									</Label>
									<Input
										{...cloudForm.register("endpoint")}
										size="md"
										placeholder={
											provider.id === "r2"
												? "https://account.r2.cloudflarestorage.com"
												: provider.id === "minio"
													? "http://localhost:9000"
													: "https://..."
										}
										className="bg-app-input"
									/>
								</div>
							)}
						</>
					)}

					{isOAuthType && (
						<>
							<div className="space-y-2">
								<Label>{t("addStorage.clientId")}</Label>
								<Input
									{...cloudForm.register("client_id")}
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.clientSecret")}</Label>
								<Input
									{...cloudForm.register("client_secret")}
									type="password"
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.accessToken")}</Label>
								<Input
									{...cloudForm.register("access_token")}
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.refreshToken")}</Label>
								<Input
									{...cloudForm.register("refresh_token")}
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.rootPathOptional")}</Label>
								<Input
									{...cloudForm.register("root")}
									size="md"
									placeholder="/"
									className="bg-app-input"
								/>
							</div>
						</>
					)}

					{isAzureType && (
						<>
							<div className="space-y-2">
								<Label>{t("addStorage.container")}</Label>
								<Input
									{...cloudForm.register("container")}
									size="md"
									placeholder="my-container"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.accountName")}</Label>
								<Input
									{...cloudForm.register("account_name")}
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.accountKey")}</Label>
								<Input
									{...cloudForm.register("account_key")}
									type="password"
									size="md"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.endpointOptional")}</Label>
								<Input
									{...cloudForm.register("endpoint")}
									size="md"
									placeholder="https://..."
									className="bg-app-input"
								/>
							</div>
						</>
					)}

					{isGCSType && (
						<>
							<div className="space-y-2">
								<Label>{t("addStorage.bucket")}</Label>
								<Input
									{...cloudForm.register("bucket")}
									size="md"
									placeholder="my-gcs-bucket"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.serviceAccountCredential")}</Label>
								<textarea
									{...cloudForm.register("credential")}
									rows={6}
									placeholder='{"type": "service_account", ...}'
									className="w-full rounded-lg border border-app-line bg-app-input px-3 py-2 text-sm text-ink font-mono"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.rootPathOptional")}</Label>
								<Input
									{...cloudForm.register("root")}
									size="md"
									placeholder="/"
									className="bg-app-input"
								/>
							</div>
							<div className="space-y-2">
								<Label>{t("addStorage.endpointOptional")}</Label>
								<Input
									{...cloudForm.register("endpoint")}
									size="md"
									placeholder="https://storage.googleapis.com"
									className="bg-app-input"
								/>
							</div>
						</>
					)}

					{cloudError && (
						<p className="text-xs text-status-error">
							{cloudError}
						</p>
					)}
				</div>
			</StorageDialog>
		);
	}

	return null;
}

/**
 * Signs a Google or Microsoft account in and mounts its drive; several
 * accounts can be added one by one. Uses WingDrive's own client when the
 * build has one, and the user's own client from Settings > Integrations
 * otherwise.
 */
function CloudSignInStep({
	provider,
	onConnected,
}: {
	provider: "google" | "microsoft";
	onConnected: (identifier: string) => void;
}) {
	const {t} = useTranslation('explorer');
	const clients = useLibraryQuery({
		type: provider === "google" ? "integrations.google.client" : "integrations.microsoft.client",
		input: {},
	});
	const {state, start, cancel, isStarting} = useIntegrationConnect((account) => {
		if (account.drive) onConnected(account.drive.identifier);
	});
	const mode = clients.data?.app ? "app" : clients.data?.custom_client_id ? "custom" : null;
	const google = provider === "google";

	return (
		<div className="space-y-3">
			<p className="text-sm text-ink-dull">{t(google ? "addStorage.googleHint" : "addStorage.oneDriveHint")}</p>
			{!mode && !clients.isLoading && (
				<p className="rounded-md border border-status-warning/25 bg-status-warning/10 px-3 py-2 text-sm text-status-warning">
					{t(google ? "addStorage.googleNotConfigured" : "addStorage.oneDriveNotConfigured")}
				</p>
			)}
			{state.phase === "waiting" ? (
				<div className="flex items-center gap-2">
					<span className="text-sm text-ink-dull">{t("addStorage.googleWaiting")}</span>
					<Button variant="gray" size="sm" onClick={() => void cancel()}>
						{t("addStorage.googleCancel")}
					</Button>
				</div>
			) : (
				<Button
					variant="accent"
					size="md"
					disabled={!mode || isStarting}
					onClick={() => {
						if (!mode) return;
						void start(
							google
								? {provider: "google", mode, services: ["drive", "photos"]}
								: {provider: "microsoft", mode}
						);
					}}
				>
					{t(google ? "addStorage.googleSignIn" : "addStorage.oneDriveSignIn")}
				</Button>
			)}
			{state.phase === "error" && (
				<p className="text-sm text-status-error">
					{t(google ? "addStorage.googleFailed" : "addStorage.oneDriveFailed", {error: state.message})}
				</p>
			)}
		</div>
	);
}
