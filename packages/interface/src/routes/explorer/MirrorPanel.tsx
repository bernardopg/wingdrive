import type {MirrorCommand, MirrorView} from '@wingdrive/ts-client';
import {useState} from 'react';
import {
	useLibraryMutation,
	useLibraryQuery,
	useWingDriveClient
} from '../../contexts/WingDriveContext';
import {useTranslation} from '../../i18n';

type Send = (command: MirrorCommand) => void;

function Pair({row, send, busy}: {row: MirrorView; send: Send; busy: boolean}) {
	const {t} = useTranslation('explorer');
	const {id, plan, summary, running} = row;
	const [resolve, setResolve] = useState(false);
	const [minutes, setMinutes] = useState(String(row.policy?.minutes || 15));
	const conflicts = row.policy?.conflicts ?? [];
	const [remove, setRemove] = useState(false);
	const [limit, setLimit] = useState(50);
	const [restore, setRestore] = useState<string>();
	const [forget, setForget] = useState(false);
	return (
		<article className="border-sidebar-line space-y-2 border-t py-3">
			<div className="flex flex-wrap items-center gap-2 font-medium break-all">
				<bdi>{row.source}</bdi>
				<span aria-hidden>→</span>
				<bdi>{row.target}</bdi>
			</div>
			<p className="text-sidebar-ink-dull text-xs break-all">
				{id} · {t('mirror.generation', {number: row.generation})}
			</p>

			{row.policy && (
				<div className="space-y-2">
					<p className="text-xs">
						{t('mirror.total', {bytes: row.verified_bytes})}
					</p>
					{row.policy.minutes > 0 && (
						<p>
							{row.enabled
								? t('mirror.next', {
										minutes: row.policy.minutes,
										date: new Date(
											row.policy.next_at * 1000
										).toLocaleString()
									})
								: t('mirror.paused')}
						</p>
					)}
					{row.policy.outcome === 'deferred' && (
						<p role="status">{t('mirror.deferred')}</p>
					)}
					{row.policy.outcome === 'interrupted' && (
						<p role="alert">{t('mirror.interrupted')}</p>
					)}
					{!plan && !row.recovery_required && row.generation > 0 && (
						<details>
							<summary className="cursor-pointer">
								{t('mirror.schedule')}
							</summary>
							<p className="my-2 text-xs">{t('mirror.safe')}</p>
							<form
								className="flex flex-wrap items-end gap-2"
								onSubmit={(e) => {
									e.preventDefault();
									send({
										Schedule: {id, minutes: Number(minutes)}
									});
								}}
							>
								<label>
									{t('mirror.minutes')}{' '}
									<input
										className="bg-app w-20 rounded-md p-1"
										type="number"
										required
										min={1}
										max={1440}
										value={minutes}
										onChange={(e) =>
											setMinutes(e.target.value)
										}
									/>
								</label>
								<button
									disabled={
										busy ||
										!row.enabled ||
										!row.history.some(
											(h) =>
												h.generation ===
													row.generation &&
												h.status === 'verified'
										)
									}
								>
									{t('mirror.saveSchedule')}
								</button>
								{row.policy.minutes > 0 && (
									<button
										disabled={busy}
										type="button"
										onClick={() =>
											send({Schedule: {id, minutes: 0}})
										}
									>
										{t('mirror.stopSchedule')}
									</button>
								)}
							</form>
						</details>
					)}
					{conflicts.length > 0 && (
						<div className="border-sidebar-line space-y-1 rounded-md border p-2">
							<strong>
								{t('mirror.review', {count: conflicts.length})}
							</strong>
							<p className="text-xs">{t('mirror.protected')}</p>
							<ul className="max-h-40 overflow-auto text-xs break-all">
								{conflicts.map((c) => (
									<li key={c.path} className="my-2">
										<bdi className="font-medium">
											{c.path}
										</bdi>
										<p>
											{t('mirror.left')}{' '}
											<code>
												{c.source === 'directory'
													? t('mirror.directory')
													: c.source}
											</code>
										</p>
										<p>
											{t('mirror.right')}{' '}
											<code>
												{c.target === 'directory'
													? t('mirror.directory')
													: c.target}
											</code>
										</p>
										{plan && c.slot != null && (
											<p>
												{t('mirror.backup')}{' '}
												<code>
													.wing-undo-mirror-{plan}
													/old-{c.slot}
												</code>
											</p>
										)}
									</li>
								))}
							</ul>
						</div>
					)}
				</div>
			)}
			{row.error && (
				<p role="alert" className="break-words">
					{row.error === 'Mirror cancelled' ? (
						t('mirror.cancelled')
					) : (
						<>
							{t('mirror.failure')} {row.error}
						</>
					)}
				</p>
			)}
			{running && (
				<div role="status">
					{t('mirror.running', {
						done: row.completed,
						total: row.total
					})}{' '}
					<p className="text-xs">
						{t('mirror.progress', {
							bytes: row.transferred,
							seconds: Math.floor(row.elapsed_ms / 1000)
						})}{' '}
						·{' '}
						{row.bytes_per_second == null
							? t('mirror.unknown')
							: t('mirror.rate', {
									rate: row.bytes_per_second,
									eta: row.eta_seconds
								})}
					</p>
					<progress
						value={row.completed}
						max={Math.max(1, row.total)}
					/>
				</div>
			)}
			{row.recovery_required && (
				<button
					disabled={busy}
					onClick={() => send({Recover: {id, receipt: null}})}
				>
					{t('mirror.recover')}
				</button>
			)}
			{!plan && !row.recovery_required && (
				<fieldset
					disabled={busy}
					className="flex flex-wrap items-center gap-2"
				>
					<button
						disabled={!row.enabled}
						onClick={() => send({Plan: {id}})}
					>
						{t('mirror.preview')}
					</button>
					<label>
						<input
							type="checkbox"
							checked={row.use_index_rules}
							onChange={(e) =>
								send({
									Edit: {
										id,
										use_index_rules: e.target.checked
									}
								})
							}
						/>{' '}
						{t('mirror.rules')}
					</label>
					<button
						onClick={() =>
							send({Enable: {id, enabled: !row.enabled}})
						}
					>
						{t(row.enabled ? 'mirror.disable' : 'mirror.enable')}
					</button>
					{forget ? (
						<>
							<span>{t('mirror.forgetWarning')}</span>
							<button onClick={() => send({Remove: {id}})}>
								{t('mirror.forget')}
							</button>
							<button onClick={() => setForget(false)}>
								{t('mirror.cancel')}
							</button>
						</>
					) : (
						<button onClick={() => setForget(true)}>
							{t('mirror.remove')}
						</button>
					)}
				</fieldset>
			)}
			{plan && (
				<div className="space-y-2">
					<p className="text-xs break-all">
						{t('mirror.plan')} <code>{plan}</code>
					</p>
					{summary && (
						<>
							<p>
								{t('mirror.summary', {
									bytes: summary.bytes_to_copy,
									replaced: summary.replacements,
									removed: summary.removals,
									conflicts: summary.conflicts
								})}
							</p>
							<ul className="max-h-40 overflow-auto text-xs">
								{summary.operations
									.slice(0, limit)
									.map((op) => (
										<li
											key={op.path}
											className="flex flex-wrap justify-between gap-2 py-1"
										>
											<bdi className="break-all">
												{op.path}
											</bdi>
											<span>
												{typeof op.change === 'string'
													? t(
															`mirror.changes.${op.change}`
														)
													: t('mirror.excluded')}{' '}
												· {op.previous_bytes} →{' '}
												{op.bytes} B
											</span>
										</li>
									))}
							</ul>
							{summary.operations.length > limit && (
								<button onClick={() => setLimit(limit + 50)}>
									{t('mirror.more')}
								</button>
							)}
							<p className="text-xs">
								{t('mirror.retention', {
									bytes: summary.bytes_to_retain
								})}
							</p>
							{summary.replacements > 0 && (
								<label className="block">
									<input
										type="checkbox"
										checked={resolve}
										onChange={(e) =>
											setResolve(e.target.checked)
										}
									/>{' '}
									{t('mirror.resolve')}
								</label>
							)}
							{summary.removals > 0 && (
								<label className="block">
									<input
										type="checkbox"
										checked={remove}
										onChange={(e) =>
											setRemove(e.target.checked)
										}
									/>{' '}
									{t('mirror.cleanup')}
								</label>
							)}
							<button
								className="bg-accent mr-2 text-white"
								disabled={
									busy ||
									(summary.replacements > 0 && !resolve) ||
									limit < summary.operations.length
								}
								onClick={() =>
									send({Confirm: {id, plan, remove}})
								}
							>
								{t(
									remove
										? 'mirror.applyRemove'
										: 'mirror.apply'
								)}
							</button>
						</>
					)}
					<button onClick={() => send({Cancel: {id, plan}})}>
						{t('mirror.cancel')}
					</button>
				</div>
			)}
			{row.history.length > 0 && (
				<details>
					<summary className="cursor-pointer">
						{t('mirror.history')}
					</summary>
					{row.history.map((h) => (
						<div
							key={h.started}
							className="my-2 space-y-1 text-xs break-words"
						>
							<p>
								{t('mirror.generation', {number: h.generation})}{' '}
								· {new Date(h.started).toLocaleString()} ·{' '}
								{h.status === 'failed:Mirror cancelled'
									? t('mirror.cancelled')
									: h.status === 'verified'
										? t('mirror.verified')
										: h.status === 'restored'
											? t('mirror.restored')
											: h.status === 'unverified'
												? t('mirror.pending')
												: t('mirror.failed')}
							</p>
							<p>
								{t('mirror.counts', {
									copied: h.copied,
									removed: h.removed,
									bytes: h.bytes
								})}
							</p>
							<p>{t('mirror.elapsed', {ms: h.elapsed_ms})}</p>
							{h.receipt &&
								!plan &&
								(restore === h.receipt ? (
									<>
										<button
											disabled={busy}
											onClick={() =>
												send({
													Recover: {
														id,
														receipt: h.receipt
													}
												})
											}
										>
											{t('mirror.confirmRestore')}
										</button>
										<button
											onClick={() =>
												setRestore(undefined)
											}
										>
											{t('mirror.cancel')}
										</button>
									</>
								) : (
									<button
										disabled={busy}
										onClick={() =>
											setRestore(h.receipt ?? undefined)
										}
									>
										{t('mirror.restore')}
									</button>
								))}
						</div>
					))}
				</details>
			)}
		</article>
	);
}

export function MirrorPanel({
	close,
	folder
}: {
	close: () => void;
	folder?: string;
}) {
	const {t} = useTranslation('explorer');
	const [source, setSource] = useState(folder ?? '');
	const [target, setTarget] = useState('');
	const client = useWingDriveClient();
	const library = client.getCurrentLibraryId();
	const query = useLibraryQuery(
		{type: 'sync.mirrors', input: null},
		{gcTime: 0, retry: false, refetchInterval: 2000}
	);
	const action = useLibraryMutation('sync.mirror');
	const data = query.data;
	const send: Send = (command) => {
		if (
			!library ||
			client.getCurrentLibraryId() !== library ||
			data?.library_id !== library
		)
			return;
		action.mutate(
			{library_id: library, command},
			{onSettled: () => void query.refetch()}
		);
	};
	const busy = !!data?.mirrors.some((r) => r.running);
	return (
		<section
			aria-label={t('mirror.title')}
			className="border-sidebar-line bg-sidebar-box/30 text-sidebar-ink [&_button]:border-sidebar-line [&_input[type=text]]:bg-app max-h-[60vh] shrink-0 space-y-3 overflow-auto border-b p-4 text-sm [&_button]:rounded-md [&_button]:border [&_button]:px-2 [&_button]:py-1 [&_button:disabled]:opacity-50 [&_input[type=text]]:w-full [&_input[type=text]]:rounded-md [&_input[type=text]]:p-2"
		>
			<div className="flex justify-between">
				<strong>{t('mirror.title')}</strong>
				<button onClick={close}>
					{t('search.libraryTools.close')}
				</button>
			</div>
			<p className="text-sidebar-ink-dull text-xs">{t('mirror.help')}</p>
			{action.error && (
				<p role="alert" className="break-all">
					{t('mirror.failure')} {action.error.message}
				</p>
			)}
			{query.isError ? (
				<p role="alert">{t('mirror.unavailable')}</p>
			) : !data || data.library_id !== library ? (
				'…'
			) : (
				<fieldset disabled={action.isPending} className="space-y-3">
					<form
						className="flex flex-wrap items-end gap-2"
						onSubmit={(e) => {
							e.preventDefault();
							send({Create: {source, target}});
						}}
					>
						<label className="min-w-0 flex-[1_1_14rem]">
							{t('mirror.source')}
							<input
								type="text"
								value={source}
								required
								onChange={(e) => setSource(e.target.value)}
							/>
						</label>
						<label className="min-w-0 flex-[1_1_14rem]">
							{t('mirror.target')}
							<input
								type="text"
								value={target}
								required
								onChange={(e) => setTarget(e.target.value)}
							/>
						</label>
						<button
							disabled={busy || source === target}
							type="submit"
						>
							{t('mirror.create')}
						</button>
					</form>
					{data.mirrors.map((row) => (
						<Pair
							key={row.id + (row.plan ?? '')}
							row={row}
							busy={busy}
							send={send}
						/>
					))}
				</fieldset>
			)}
		</section>
	);
}
