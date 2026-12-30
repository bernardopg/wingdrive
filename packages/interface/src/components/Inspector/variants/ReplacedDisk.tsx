import {WarningCircle} from '@phosphor-icons/react';
import type {Location} from '@wingdrive/ts-client';

import {useLibraryQuery} from '../../../contexts/WingDriveContext';
import {useTranslation} from '../../../i18n';
import {openAcceptDiskDialog} from '../../modals/AcceptDiskModal';

/**
 * Says why a location is not available. When another disk is mounted in the place of its own, the
 * person can say that it holds the same files.
 */
export function ReplacedDisk({location}: {location: Pick<Location, 'id' | 'is_available'>}) {
	const {t} = useTranslation('inspector');
	const {data} = useLibraryQuery(
		{type: 'locations.replaced_disk', input: {location_id: location.id}},
		{enabled: !location.is_available, retry: false, refetchInterval: 10000}
	);
	if (location.is_available) return null;
	const disk = data?.replaced;
	return (
		<div
			role="status"
			className="border-app-line bg-app-box mx-2 space-y-2 rounded-lg border p-3 text-xs leading-5"
		>
			<p className="flex items-start gap-2">
				<WarningCircle className="text-status-warning mt-0.5 shrink-0" size={16} />
				<span className="min-w-0 break-words">
					{disk ? t('replacedDisk.another', {path: disk.mount_point}) : t('replacedDisk.away')}
				</span>
			</p>
			{disk && (
				<>
					<p className="text-ink-dull">{t('replacedDisk.hint')}</p>
					<button
						type="button"
						className="border-app-line bg-app-button hover:bg-app-hover w-full rounded-md border px-2.5 py-1.5 font-medium"
						onClick={() => void openAcceptDiskDialog(disk)}
					>
						{t('replacedDisk.compare')}
					</button>
				</>
			)}
		</div>
	);
}
