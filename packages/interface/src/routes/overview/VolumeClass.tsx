import type {DiskType, Volume} from '@wingdrive/ts-client';
import {Button, toast} from '@wingdrive/primitives';
import clsx from 'clsx';
import {useLibraryMutation} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';

/** Medium of a volume: what the user chose, or else what detection suggests. */
export function volumeClass(volume: Volume): DiskType {
	return volume.user_class ?? volume.disk_type ?? 'Unknown';
}

/** The badge of a volume: its type, and who says so. */
export function useVolumeClassLabel(volume: Volume): string {
	const {t} = useTranslation('navigation');
	const type = volumeClass(volume);
	if (type === 'Unknown') return t('volumes.class.notDetected');
	const source = volume.user_class
		? t('volumes.class.chosen')
		: t(`volumes.class.confidence.${volume.class_evidence?.confidence ?? 'Unknown'}`);
	return `${t(`volumes.class.types.${type}`)} · ${source}`;
}

const choices = [null, 'SSD', 'HDD', 'Network', 'Virtual'] as const;

interface VolumeClassProps {
	id: string;
	volume: Volume;
	/** Whether the disk belongs to this device. Its class is measured and chosen there. */
	isLocal: boolean;
}

/** What WingDrive thinks a disk is, the signals behind it, and the choice of the user. */
export function VolumeClass({id, volume, isLocal}: VolumeClassProps) {
	const {t} = useTranslation('navigation');
	const setClass = useLibraryMutation('volumes.set_class');
	const speedTest = useLibraryMutation('volumes.speed_test');
	const name = volume.display_name || volume.name;
	const detected = volume.disk_type ?? 'Unknown';
	const {confidence = 'Unknown', signals = []} = volume.class_evidence ?? {};
	const chosen = volume.user_class ?? null;

	const choose = async (value: DiskType | null) => {
		if (value === chosen) return;
		try {
			await setClass.mutateAsync({volume_id: volume.id, class: value});
			toast.success(t('volumes.class.saved'));
		} catch (error) {
			toast.error(t('volumes.class.saveFailed', {error: String(error)}));
		}
	};
	const measure = async () => {
		try {
			await speedTest.mutateAsync({fingerprint: volume.fingerprint});
			toast.success(t('volumes.class.measured', {name}));
		} catch (error) {
			toast.error(t('volumes.class.measureFailed', {name, error: String(error)}));
		}
	};

	return (
		<section
			id={id}
			aria-label={t('volumes.class.details', {name})}
			className="border-app-line/50 text-ink-dull space-y-3 border-t px-3 py-3 text-xs"
		>
			<div className="space-y-1.5">
				<p className="text-ink">
					{detected === 'Unknown'
						? t('volumes.class.cannotTell')
						: t('volumes.class.detected', {
								type: t(`volumes.class.types.${detected}`),
								confidence: t(`volumes.class.confidence.${confidence}`)
							})}
				</p>
				{signals.length > 0 ? (
					<ul className="list-disc space-y-0.5 pl-4">
						{signals.map((signal) => {
							const {type, ...values} = signal;
							const text =
								signal.type === 'Probe' && signal.spread ? 'ProbeSpread' : type;
							return <li key={type}>{t(`volumes.class.signals.${text}`, values)}</li>;
						})}
					</ul>
				) : (
					<p>{t('volumes.class.noSignals')}</p>
				)}
			</div>

			{isLocal && volume.is_mounted && (
				<div className="flex flex-wrap items-center gap-2">
					{volume.is_read_only ? (
						<p>{t('volumes.class.measureReadOnly')}</p>
					) : (
						<>
							<Button
								variant="gray"
								size="sm"
								disabled={speedTest.isPending}
								onClick={() => void measure()}
							>
								{speedTest.isPending
									? t('volumes.class.measuring')
									: t('volumes.class.measure')}
							</Button>
							<p className="min-w-0 flex-1 basis-40">{t('volumes.class.measureHint')}</p>
						</>
					)}
				</div>
			)}

			{!isLocal ? (
				<p>{t('volumes.class.chooseThere')}</p>
			) : !volume.is_tracked ? (
				<p>{t('volumes.class.chooseTracked')}</p>
			) : (
				<fieldset disabled={setClass.isPending} className="space-y-1.5 disabled:opacity-60">
					<legend className="text-ink">{t('volumes.class.choose')}</legend>
					<div className="flex flex-wrap gap-1.5">
						{choices.map((value) => (
							<button
								key={value ?? 'automatic'}
								type="button"
								aria-pressed={value === chosen}
								onClick={() => void choose(value)}
								className={clsx(
									'rounded-md border px-2 py-1 transition-colors',
									value === chosen
										? 'bg-accent/10 border-accent/30 text-link'
										: 'bg-app-box border-app-line text-ink hover:bg-app-hover'
								)}
							>
								{value
									? t(`volumes.class.types.${value}`)
									: t('volumes.class.automatic')}
							</button>
						))}
					</div>
				</fieldset>
			)}
		</section>
	);
}
