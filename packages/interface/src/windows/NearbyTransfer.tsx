import {
	CheckCircle,
	Copy,
	DownloadSimple,
	File,
	PaperPlaneTilt,
	ShieldCheck,
	Spinner,
	WarningCircle,
	WifiHigh
} from '@phosphor-icons/react';
import QRCode from 'qrcode';
import {useEffect, useRef, useState} from 'react';
import type {Platform} from '../contexts/PlatformContext';
import {useTranslation} from '../i18n';
import {formatBytes} from '../routes/explorer/utils';

type Nearby = NonNullable<Platform['nearby']>;
type Phase =
	| 'idle'
	| 'picker'
	| 'invite'
	| 'code'
	| 'offer'
	| 'progress'
	| 'done'
	| 'declined'
	| 'failed'
	| 'exists'
	| 'expired';
type Props = {
	mode: 'send' | 'receive';
	api: Nearby;
	onBusy: (busy: boolean) => void;
};

const button =
	'inline-flex min-h-10 items-center justify-center gap-2 rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-50';
const primary = button + ' bg-accent text-accent-ink hover:bg-accent/90';
const secondary = button + ' border border-app-line hover:bg-app-hover';
const field =
	'w-full min-w-0 rounded-lg border border-app-line bg-app-input px-3 py-2 text-sm text-ink placeholder:text-ink-faint focus:outline-none focus:ring-2 focus:ring-accent';

export function validInvitation(input: string) {
	const parts =
		/^[0-9a-f]{64}@(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3}):(\d{1,5})$/i.exec(
			input
		);
	if (!parts) return false;
	const [a, b, c, d, port] = parts.slice(1).map(Number);
	return (
		Math.max(a, b, c, d) <= 255 &&
		port > 0 &&
		port <= 65535 &&
		(a === 10 ||
			(a === 172 && b >= 16 && b <= 31) ||
			(a === 192 && b === 168))
	);
}

function Invitation({text, copy}: {text: string; copy: Nearby['copy']}) {
	const {t} = useTranslation('dialogs');
	const [qr, setQr] = useState('');
	const [status, setStatus] = useState<'copy' | 'copied' | 'copyFailed'>(
		'copy'
	);
	useEffect(() => {
		let live = true;
		void QRCode.toDataURL(text, {width: 160, margin: 2})
			.then((url) => {
				if (live) setQr(url);
			})
			.catch(() => {});
		return () => {
			live = false;
		};
	}, [text]);
	return (
		<div className="flex flex-col items-center gap-4 min-[520px]:flex-row">
			{qr && (
				<img
					className="size-28 shrink-0 rounded-lg sm:size-36"
					src={qr}
					alt={t('nearby.qr')}
				/>
			)}
			<div className="min-w-0 flex-1 space-y-3">
				<p className="text-ink-dull text-sm">{t('nearby.share')}</p>
				<code
					dir="ltr"
					className="block text-xs leading-5 break-all select-all"
				>
					{text}
				</code>
				<button
					type="button"
					className={secondary}
					onClick={() => {
						void copy(text)
							.then(() => setStatus('copied'))
							.catch(() => setStatus('copyFailed'));
					}}
				>
					<Copy size={16} />
					{t(`nearby.${status}`)}
				</button>
			</div>
		</div>
	);
}

export function NearbyTransfer({mode, api, onBusy}: Props) {
	const {t} = useTranslation('dialogs');
	const sending = mode === 'send';
	const [networks, setNetworks] = useState<[string, string][]>();
	const [bind, setBind] = useState('');
	const [refresh, setRefresh] = useState(0);
	const [invite, setInvite] = useState('');
	const [code, setCode] = useState('');
	const [path, setPath] = useState('');
	const [name, setName] = useState('');
	const [size, setSize] = useState(0);
	const [bytes, setBytes] = useState(0);
	const [deadline, setDeadline] = useState(0);
	const [remaining, setRemaining] = useState(0);
	const [phase, setPhase] = useState<Phase>('idle');
	const [answering, setAnswering] = useState(false);
	const [cancelling, setCancelling] = useState(false);
	const running = useRef(false);
	const busy = ['picker', 'invite', 'code', 'offer', 'progress'].includes(
		phase
	);
	const valid = validInvitation(invite);
	const validCode = /^[0-9a-f]{16}$/.test(code);
	useEffect(() => {
		let live = true;
		void api
			.networks()
			.then((items) => {
				if (live) {
					setNetworks(items);
					setBind(items[0]?.[0] ?? '');
				}
			})
			.catch(() => {
				if (live) setNetworks([]);
			});
		return () => {
			live = false;
		};
	}, [api, refresh]);
	useEffect(
		() => () => {
			if (running.current) void api.answer('cancel').catch(() => {});
		},
		[api]
	);
	useEffect(() => {
		if (!deadline || (phase !== 'invite' && phase !== 'offer')) return;
		const tick = () =>
			setRemaining(
				Math.max(0, Math.ceil((deadline - Date.now()) / 1000))
			);
		tick();
		const timer = setInterval(tick, 250);
		return () => clearInterval(timer);
	}, [deadline, phase]);

	const reset = () => {
		setPhase('idle');
		setInvite('');
		setCode('');
		setName('');
		setPath('');
		setAnswering(false);
		setCancelling(false);
		setDeadline(0);
		setBytes(0);
		setSize(0);
	};
	const start = async () => {
		if (running.current || !bind || (sending && !valid)) return;
		running.current = true;
		onBusy(true);
		setPhase('picker');
		try {
			await api.start(
				bind,
				sending ? invite : null,
				t(sending ? 'nearby.pick' : 'nearby.save'),
				([kind, value, extra]) => {
					switch (kind) {
						case 'file':
							setPath(value);
							break;
						case 'invite':
							setInvite(value);
							setRemaining(Number(extra));
							setDeadline(Date.now() + Number(extra) * 1000);
							setPhase(kind);
							break;
						case 'offer':
							setName(
								value.replace(/[\p{Cc}\p{Bidi_Control}]/gu, '�')
							);
							setSize(Number(extra));
							setPhase(kind);
							break;
						case 'code':
							setCode(value);
							setPhase(kind);
							break;
						case 'progress':
							setBytes(Number(value));
							setSize(Number(extra));
							setPhase(kind);
							break;
						case 'cancelled':
							reset();
							break;
						case 'done':
						case 'declined':
						case 'expired':
						case 'exists':
						case 'failed':
							setPhase(kind);
							break;
						default:
							setPhase('failed');
					}
				}
			);
		} catch {
			setPhase('failed');
		} finally {
			running.current = false;
			onBusy(false);
		}
	};
	const answer = (value: string) => {
		const pending = value === 'cancel' ? setCancelling : setAnswering;
		pending(true);
		void api.answer(value).catch(() => pending(false));
	};
	const Icon = sending ? PaperPlaneTilt : DownloadSimple;
	return (
		<section className="space-y-2 sm:space-y-4">
			{phase === 'idle' ? (
				<>
					<div className="space-y-1">
						<h2 className="text-lg font-semibold">
							{t(
								sending
									? 'nearby.sendTitle'
									: 'nearby.receiveTitle'
							)}
						</h2>
						<p className="text-ink-dull text-sm leading-5">
							{t(
								sending
									? 'nearby.sendHint'
									: 'nearby.receiveHint'
							)}
						</p>
					</div>
					<form
						className="bg-app-box border-app-line space-y-4 rounded-xl border p-4 sm:p-5"
						onSubmit={(event) => {
							event.preventDefault();
							void start();
						}}
					>
						<label className="flex flex-col gap-2 text-sm">
							<span className="flex items-center gap-2 font-medium">
								<WifiHigh size={17} />
								{t('nearby.network')}
							</span>
							{networks?.length === 0 ? (
								<span className="flex flex-wrap items-center justify-between gap-2">
									<span role="alert">
										{t('nearby.offline')}
									</span>
									<button
										type="button"
										className={secondary}
										onClick={() => {
											setNetworks(undefined);
											setRefresh(refresh + 1);
										}}
									>
										{t('nearby.refresh')}
									</button>
								</span>
							) : (
								<select
									className={field}
									value={bind}
									disabled={!networks}
									onChange={(e) => setBind(e.target.value)}
								>
									{networks?.map(([ip, label]) => (
										<option key={ip} value={ip}>
											{label} · {ip}
										</option>
									))}
								</select>
							)}
						</label>
						{sending && (
							<label className="flex flex-col gap-2 text-sm">
								<span className="font-medium">
									{t('nearby.inviteLabel')}
								</span>
								<textarea
									dir="ltr"
									rows={2}
									className={
										field +
										' resize-none font-mono text-xs leading-5'
									}
									spellCheck={false}
									autoComplete="off"
									placeholder={t('nearby.placeholder')}
									value={invite}
									onChange={(e) =>
										setInvite(e.target.value.trim())
									}
								/>
								{invite && !valid && (
									<span
										role="alert"
										className="text-status-error block text-xs"
									>
										{t('nearby.invalid')}
									</span>
								)}
							</label>
						)}
						<button
							type="submit"
							className={primary + ' w-full'}
							disabled={!bind || (sending && !valid)}
						>
							<Icon size={18} weight="bold" />
							{t(sending ? 'nearby.pick' : 'nearby.create')}
						</button>
					</form>
					<p className="text-ink-dull flex items-start gap-2 px-1 text-xs leading-5">
						<ShieldCheck
							size={18}
							className="text-link shrink-0"
						/>
						{t('nearby.privacy')}
					</p>
				</>
			) : (
				<div className="bg-app-box border-app-line space-y-2 rounded-xl border p-3 sm:space-y-4 sm:p-5">
					<div className="flex flex-wrap items-center justify-between gap-2">
						<h2
							role="status"
							className="flex items-center gap-2 text-base font-semibold"
						>
							{phase === 'done' ? (
								<CheckCircle
									size={22}
									className="text-status-success"
								/>
							) : !busy ? (
								<WarningCircle size={22} />
							) : phase === 'picker' || phase === 'progress' ? (
								<Spinner className="animate-spin" size={20} />
							) : null}
							{t(`nearby.phase.${phase}`)}
						</h2>
						{(phase === 'invite' || phase === 'offer') && (
							<span className="text-ink-dull text-xs tabular-nums">
								{t('nearby.expires', {seconds: remaining})}
							</span>
						)}
					</div>
					{phase === 'invite' && (
						<Invitation text={invite} copy={api.copy} />
					)}
					{phase === 'code' && (
						<>
							<p className="text-ink-dull text-sm">
								{t('nearby.compare')}
							</p>
							<code className="bg-app block rounded-lg px-2 py-4 text-center text-xl tracking-widest break-all select-all">
								{code}
							</code>
						</>
					)}
					{phase === 'offer' && (
						<form
							className="space-y-2 sm:space-y-4"
							onSubmit={(e) => {
								e.preventDefault();
								if (validCode && remaining && !answering)
									answer(code);
							}}
						>
							<div className="flex items-center gap-2 text-sm">
								<File size={20} className="shrink-0" />
								<bdi className="break-all">{name}</bdi>
								<span className="text-ink-dull shrink-0">
									{formatBytes(size)}
								</span>
							</div>
							<label className="flex flex-col gap-2 text-sm">
								<span>{t('nearby.confirm')}</span>
								<input
									autoFocus
									autoComplete="off"
									spellCheck={false}
									dir="ltr"
									className={
										field + ' font-mono tracking-wider'
									}
									value={code}
									onChange={(e) =>
										setCode(
											e.target.value.trim().toLowerCase()
										)
									}
								/>
							</label>
							<div className="flex gap-2">
								<button
									className={secondary}
									type="button"
									disabled={answering}
									onClick={() => answer('decline')}
								>
									{t('wingdrop.decline')}
								</button>
								<button
									className={primary + ' flex-1'}
									disabled={
										!validCode || answering || !remaining
									}
								>
									{t('nearby.accept')}
								</button>
							</div>
						</form>
					)}
					{phase === 'progress' && (
						<div className="space-y-1">
							<progress
								className="accent-accent h-2 w-full"
								aria-label={t('nearby.phase.progress')}
								value={bytes}
								max={size || 1}
							/>
							<p className="text-ink-dull text-xs tabular-nums">
								{formatBytes(bytes)} / {formatBytes(size)}
							</p>
						</div>
					)}
					{path && (
						<p className="text-ink-dull text-xs leading-5 break-all">
							{t(
								sending ? 'nearby.source' : 'nearby.destination'
							)}{' '}
							<bdi>{path}</bdi>
						</p>
					)}
					{!busy && (
						<button
							type="button"
							className={secondary}
							onClick={reset}
						>
							{t(
								phase === 'done'
									? 'nearby.again'
									: 'nearby.retry'
							)}
						</button>
					)}
					{busy && phase !== 'offer' && phase !== 'picker' && (
						<button
							type="button"
							disabled={
								cancelling ||
								(phase === 'progress' && bytes >= size)
							}
							className={secondary}
							onClick={() => answer('cancel')}
						>
							{t('nearby.cancel')}
						</button>
					)}
				</div>
			)}
		</section>
	);
}
