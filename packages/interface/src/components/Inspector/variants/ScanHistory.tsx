import {
	ClockCounterClockwise,
	FunnelX,
	ShieldCheck,
	WarningCircle
} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import {useState} from 'react';
import {
	useLibraryMutation,
	useLibraryQuery
} from '../../../contexts/WingDriveContext';
import {uiLocale, useTranslation} from '../../../i18n';

const button =
	'rounded-md border border-app-line bg-app-box px-2.5 py-1.5 font-medium hover:bg-app-hover disabled:opacity-50';
function useHistory(id: string, before: number | null = null) {
	return useLibraryQuery(
		{
			type: 'locations.scanHistory',
			input: {location_id: id, before, patterns: null}
		},
		{retry: false, refetchInterval: before ? false : 10000}
	);
}

/** Name of the device in a path. What the path has can be an ID, which tells a person nothing. */
export function DeviceName({slug}: {slug: string}) {
	const {data: devices} = useLibraryQuery({
		type: 'devices.list',
		input: {include_offline: true, include_details: false}
	});
	return <>{devices?.find((device) => device.slug === slug)?.name ?? slug}</>;
}

export function LocationAccess({id}: {id: string}) {
	const {t} = useTranslation('inspector');
	const {data, isLoading} = useHistory(id);
	const Icon = data?.readable ? ShieldCheck : WarningCircle;
	return (
		<p
			role="status"
			className="bg-app-box flex items-start gap-2 rounded-lg p-3 text-xs leading-5"
		>
			<Icon className="mt-0.5 shrink-0" size={16} />
			{isLoading
				? t('recovery.loading')
				: !data
					? t('scanReview.error')
					: !data.local
						? t('scanReview.remote')
						: data.readable
							? t('scanReview.readable')
							: t('scanReview.unavailable')}
		</p>
	);
}

export function ScanHistory({id}: {id: string}) {
	const {t} = useTranslation('inspector');
	const [pages, setPages] = useState<number[]>([]);
	const query = useHistory(id, pages[pages.length - 1] ?? null);
	const {data} = query;
	return (
		<section className="space-y-3">
			<h3 className="flex items-center gap-2 font-semibold">
				<ClockCounterClockwise size={16} />
				{t('scanReview.title')}
			</h3>
			{!data ? (
				<p role="status">
					{query.isLoading
						? t('recovery.loading')
						: t('scanReview.error')}
				</p>
			) : !data.local ? (
				<p>{t('scanReview.remote')}</p>
			) : !data.scans.length ? (
				<p>{t('scanReview.empty')}</p>
			) : (
				<ol className="divide-app-line divide-y">
					{data.scans.map((scan) => (
						<li key={scan.id} className="space-y-1.5 py-2.5">
							<div className="flex flex-wrap items-center justify-between gap-1">
								<span
									className={
										scan.status === 'failed' ||
										scan.status === 'partial'
											? 'text-status-error'
											: 'font-medium'
									}
								>
									{t(`scanReview.state.${scan.status}`, {
										defaultValue: t(
											'scanReview.state.unknown'
										)
									})}
								</span>
								{scan.files != null && (
									<span className="text-ink-dull">
										{t('scanReview.files', {
											count: scan.files
										})}
									</span>
								)}
							</div>
							<time
								className="text-ink-dull tabular-nums"
								dateTime={new Date(
									scan.started * 1000
								).toISOString()}
							>
								{new Date(scan.started * 1000).toLocaleString(
									uiLocale()
								)}
							</time>
						</li>
					))}
				</ol>
			)}
			<div className="flex flex-wrap gap-2">
				{pages.length > 0 && (
					<button
						className={button}
						onClick={() => setPages(pages.slice(0, -1))}
					>
						{t('scanReview.newer')}
					</button>
				)}
				{data?.next != null && (
					<button
						className={button}
						onClick={() => {
							if (data.next != null)
								setPages([...pages, data.next]);
						}}
					>
						{t('scanReview.older')}
					</button>
				)}
			</div>
		</section>
	);
}

export function Exclusions({id, current}: {id: string; current: string}) {
	const {t} = useTranslation('inspector');
	const [draft, setDraft] = useState(current);
	const [review, setReview] = useState<string[] | null>(null);
	const access = useHistory(id);
	const preview = useLibraryQuery(
		{
			type: 'locations.scanHistory',
			input: {location_id: id, before: null, patterns: review}
		},
		{enabled: review !== null, retry: false, refetchOnWindowFocus: false}
	);
	const apply = useLibraryMutation('locations.applyExclusions');
	const result =
		review !== null && !preview.isFetching && !preview.isError
			? preview.data?.review
			: null;
	const save = async () => {
		if (!review || !result || apply.isPending) return;
		try {
			await apply.mutateAsync({
				location_id: id,
				patterns: review,
				token: result.token
			});
			toast.success(t('scanReview.started'));
			void access.refetch();
		} catch {
			toast.error(t('scanReview.changed'));
		}
		setReview(null);
	};
	return (
		<fieldset
			disabled={apply.isPending || !access.data?.readable}
			className="border-app-line space-y-2 border-t pt-4 text-xs disabled:opacity-60"
		>
			<label className="block space-y-2">
				<span className="flex items-center gap-2 font-semibold">
					<FunnelX size={16} />
					{t('scanReview.patterns')}
				</span>
				<span className="text-ink-dull block leading-5">
					{t('scanReview.hint')}
				</span>
				<textarea
					rows={3}
					className="border-app-line bg-app-input focus:ring-accent block w-full rounded-md border p-2 font-mono focus:ring-2"
					spellCheck={false}
					value={draft}
					placeholder={'*.tmp\ncache/**'}
					onChange={(event) => {
						setDraft(event.target.value);
						setReview(null);
					}}
				/>
			</label>
			{!access.data?.readable && <LocationAccess id={id} />}
			<div className="flex flex-wrap gap-2">
				<button
					className={button}
					disabled={preview.isFetching && review !== null}
					onClick={() => {
						if (review !== null) void preview.refetch();
						else
							setReview(
								draft
									.split('\n')
									.map((v) => v.trim())
									.filter(Boolean)
							);
					}}
				>
					{t('scanReview.preview')}
				</button>
				{draft !== current && (
					<button
						className="text-link"
						onClick={() => {
							setDraft(current);
							setReview(null);
						}}
					>
						{t('scanReview.undo')}
					</button>
				)}
			</div>
			{review !== null && (
				<div
					role="status"
					className="bg-app-box space-y-2 rounded-lg p-3 leading-5"
				>
					{preview.isError ? (
						<p>{t('scanReview.invalid')}</p>
					) : !result ? (
						<p>{t('recovery.loading')}</p>
					) : (
						<>
							<p className="font-medium">
								{t('scanReview.matches', {
									count: result.matches
								})}
							</p>
							<ul className="text-ink-dull space-y-1 break-all">
								{result.examples.map((path) => (
									<li key={path}>
										<bdi>{path}</bdi>
									</li>
								))}
							</ul>
							<p>{t('scanReview.indexOnly')}</p>
							<button
								className="bg-accent w-full rounded-md px-3 py-2 font-medium text-accent-ink"
								onClick={() => void save()}
							>
								{t('scanReview.apply')}
							</button>
						</>
					)}
				</div>
			)}
		</fieldset>
	);
}
