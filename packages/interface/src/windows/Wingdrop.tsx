import {
	ArrowsClockwise,
	CheckCircle,
	HourglassMedium,
	DownloadSimple,
	PaperPlaneTilt,
	Spinner,
	Users,
	WarningCircle,
	X
} from '@phosphor-icons/react';
import type {Device, WingdropOutgoing} from '@wingdrive/ts-client';
import {useRef, useState} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useTranslation} from '../i18n';
import {pairAgain} from '../components/Devices/pairAgain';
import {describeDevice, useDeviceHealth, type DeviceState} from '../components/Devices/useDeviceHealth';
import {IncomingDrops} from '../components/Wingdrop/IncomingDrops';
import {TrustedDevices} from '../components/Wingdrop/TrustedDevices';
import {sentFraction, useOutgoingDrops, useTimeLeft} from '../components/Wingdrop/useOutgoingDrops';
import {describeSentDrop} from '../components/Wingdrop/wingdropErrors';
import {
	useWingdrop,
	type WingdropOutcome,
	type WingdropStage
} from '../routes/explorer/hooks/useWingdrop';
import {NearbyTransfer} from './NearbyTransfer';

interface WingdropProps {
	onClose?: () => void;
}

type SendState = ({status: 'offering'} | WingdropStage | WingdropOutcome) & {
	/** When the other device stops waiting for an answer */
	expiresAt?: string | null;
};

/** What a row says about a drop the core tracks. */
function dropState(drop: WingdropOutgoing): SendState {
	const jobId = drop.job_id;
	if (drop.state === 'offering' || drop.state === 'completed') return {status: drop.state};
	if (drop.state === 'waiting') return {status: 'waiting', jobId, expiresAt: drop.expires_at};
	if (drop.state === 'sending') return {status: 'sending', jobId, fraction: sentFraction(drop)};
	const error = describeSentDrop(drop);
	return error ? {status: 'failed', error} : {status: 'cancelled'};
}

/** Whether the drop has not ended, so the device takes no other one from here. */
function isActive(state: SendState | undefined) {
	return state?.status === 'offering' || state?.status === 'waiting' || state?.status === 'sending';
}

function initials(name: string) {
	return (
		name
			.split(/[\s-]+/)
			.filter(Boolean)
			.slice(0, 2)
			.map((part) => part[0]?.toUpperCase())
			.join('') || '?'
	);
}

type Mode = 'send' | 'receive' | 'paired';

export function Wingdrop({onClose}: WingdropProps) {
	const {t} = useTranslation('dialogs');
	const {nearby} = usePlatform();
	const [mode, setMode] = useState<Mode>(nearby ? 'send' : 'paired');
	const [pairedMounted, setPairedMounted] = useState(!nearby);
	const [busy, setBusy] = useState(false);
	const tabs = [
		{mode: 'send', icon: PaperPlaneTilt},
		{mode: 'receive', icon: DownloadSimple},
		{mode: 'paired', icon: Users}
	] as const;
	return (
		<div className="bg-app text-ink flex h-full min-h-0 flex-col">
			<header className="border-app-line flex shrink-0 items-center justify-between gap-3 border-b px-5 py-3">
				<h1 className="flex items-center gap-2 text-sm font-semibold">
					<PaperPlaneTilt
						weight="fill"
						className="text-accent size-5"
					/>
					Wingdrop
				</h1>
				{onClose && (
					<button
						type="button"
						className="text-ink-dull hover:bg-app-hover rounded-md p-1.5"
						aria-label={t('common.close')}
						onClick={onClose}
					>
						<X size={16} />
					</button>
				)}
			</header>
			<main className="min-h-0 flex-1 overflow-auto">
				<div className="mx-auto flex min-h-full w-full max-w-xl flex-col justify-center gap-2 px-4 py-2 sm:gap-5 sm:px-8 sm:py-5">
					{nearby && (
						<div
							role="group"
							aria-label={t('nearby.mode')}
							className="bg-app-box border-app-line grid grid-cols-3 gap-1 rounded-xl border p-1"
						>
							{tabs.map(({mode: value, icon: Icon}) => (
								<button
									key={value}
									type="button"
									disabled={busy && mode !== value}
									aria-pressed={mode === value}
									onClick={() => {
										if (value === 'paired')
											setPairedMounted(true);
										setMode(value);
									}}
									className={`flex items-center justify-center gap-2 rounded-lg px-1 py-2 text-sm font-medium disabled:opacity-50 ${mode === value ? 'bg-accent text-white shadow-sm' : 'text-ink-dull hover:bg-app-hover'}`}
								>
									<Icon
										className="hidden size-4 sm:block"
										weight="bold"
									/>
									{t(`nearby.${value}`)}
								</button>
							))}
						</div>
					)}
					{nearby && mode !== 'paired' && (
						<NearbyTransfer
							key={mode}
							mode={mode}
							api={nearby}
							onBusy={setBusy}
						/>
					)}
					<div hidden={mode !== 'paired'}>
						{pairedMounted && <PairedDevices />}
					</div>
				</div>
			</main>
		</div>
	);
}

function PairedDevices() {
	const {t} = useTranslation('dialogs');
	const platform = usePlatform();
	const {paired, sendPaths, cancelSend} = useWingdrop();
	const {stateOf: healthOf} = useDeviceHealth();
	const [states, setStates] = useState<Record<string, SendState>>({});

	const devices = [...paired].sort(
		(a, b) => Number(healthOf(b).isConnected) - Number(healthOf(a).isConnected)
	);

	// The core knows every drop, also one started from another window. Those that ended
	// before this window opened, or before the next send, are history.
	const {data: sent} = useOutgoingDrops();
	const history = useRef<Set<string>>(null);
	const isOver = (drop: WingdropOutgoing) => !isActive(dropState(drop));
	if (sent && !history.current) history.current = new Set(sent.filter(isOver).map((drop) => drop.drop_id));
	const stateOf = (id: string): SendState | undefined => {
		const drop = sent?.find((drop) => drop.device_id === id && !history.current?.has(drop.drop_id));
		return drop ? dropState(drop) : states[id];
	};

	const update = (id: string, state: SendState) =>
		setStates((states) => ({...states, [id]: state}));

	const choose = async (device: Device) => {
		const health = healthOf(device);
		if (health.needsPairing) return pairAgain(device.name);
		if (!health.isConnected || !platform.openFilePickerDialog) return;
		if (isActive(stateOf(device.id))) return;
		const picked = await platform.openFilePickerDialog({
			title: t('wingdrop.chooseFiles', {name: device.name}),
			multiple: true
		});
		const files = (
			Array.isArray(picked) ? picked : picked ? [picked] : []
		).filter(Boolean);
		if (files.length === 0) return;
		sent?.filter((drop) => drop.device_id === device.id && isOver(drop)).forEach((drop) => history.current?.add(drop.drop_id));
		update(device.id, {status: 'offering'});
		const outcome = await sendPaths(
			device,
			// The daemon resolves the `local` slug to this device.
			files.map((path) => ({Physical: {device_slug: 'local', path}})),
			(stage) => update(device.id, stage)
		);
		update(device.id, outcome);
	};

	return (
		<div className="space-y-3">
			<IncomingDrops />
			<div className="border-app-line bg-app-box rounded-xl border p-5">
				{devices.length === 0 ? (
					<div className="py-6 text-center">
						<Users size={40} className="text-ink-faint mx-auto mb-3" />
						<h2 className="font-semibold">{t('wingdrop.noDevices')}</h2>
						<p className="text-ink-dull mx-auto mt-2 max-w-xs text-sm">
							{t('wingdrop.pairFirst')}
						</p>
					</div>
				) : (
					<>
						<p className="text-ink-dull mb-3 text-sm">
							{t('wingdrop.pickDevice')}
						</p>
						<ul className="space-y-1">
							{devices.map((device) => (
								<SendTarget
									key={device.id}
									device={device}
									health={healthOf(device)}
									state={stateOf(device.id)}
									onChoose={() => void choose(device)}
									onCancel={(jobId) => void cancelSend(jobId)}
								/>
							))}
						</ul>
					</>
				)}
			</div>
			{devices.length > 0 && (
				<section aria-labelledby="wingdrop-trust" className="border-app-line bg-app-box rounded-xl border">
					<div className="border-app-line border-b px-4 py-3">
						<h2 id="wingdrop-trust" className="text-sm font-semibold">{t('wingdrop.trust.title')}</h2>
						<p className="text-ink-dull mt-0.5 text-xs">{t('wingdrop.trust.description')}</p>
					</div>
					<TrustedDevices />
				</section>
			)}
		</div>
	);
}

function SendTarget({
	device,
	health,
	state,
	onChoose,
	onCancel
}: {
	device: Device;
	/** Choosing a device whose pairing is broken pairs again. */
	health: DeviceState;
	state?: SendState;
	onChoose: () => void;
	onCancel: (jobId: string) => void;
}) {
	const {t} = useTranslation('dialogs');
	const active = isActive(state);
	const {needsPairing} = health;
	const canChoose = (health.isConnected || needsPairing) && !active;
	const percent = state?.status === 'sending' ? Math.round(state.fraction * 100) : 0;
	const timeLeft = useTimeLeft(state?.status === 'waiting' ? state.expiresAt : null);
	// What the person should know before choosing files; the last failed send says so itself.
	const hasProblem = health.severity === 'error' || health.severity === 'warning';
	const isError = state ? state.status === 'failed' : health.severity === 'error';
	const caption = () => {
		if (needsPairing && !active) return describeDevice(health, device.name).details[0];
		switch (state?.status) {
			case 'offering':
				return t('wingdrop.offering');
			case 'waiting':
				return timeLeft
					? t('wingdrop.waitingForTime', {name: device.name, time: timeLeft})
					: t('wingdrop.waitingFor', {name: device.name});
			case 'sending':
				return t('wingdrop.sendingPercent', {percent});
			case 'completed':
				return t('wingdrop.delivered');
			case 'cancelled':
				return t('wingdrop.notDelivered');
			case 'unknown':
				return t('wingdrop.stillRunning');
			case 'failed':
				return state.error;
			default:
				return hasProblem
					? describeDevice(health, device.name).details[0]
					: t(health.isConnected ? 'wingdrop.online' : 'wingdrop.offline');
		}
	};

	return (
		<li className="flex items-center gap-2">
			<button
				type="button"
				disabled={!canChoose}
				className={`hover:enabled:bg-app-hover focus-visible:ring-accent flex min-w-0 flex-1 items-center gap-3 rounded-lg p-2 text-left outline-none focus-visible:ring-2 ${active ? '' : 'disabled:opacity-60'}`}
				onClick={onChoose}
			>
				<span className="text-accent bg-accent/10 flex size-10 shrink-0 items-center justify-center rounded-full font-semibold">
					{state?.status === 'waiting' ? (
						<HourglassMedium size={20} />
					) : active ? (
						<Spinner className="animate-spin" size={20} />
					) : needsPairing || (!state && health.severity === 'error') ? (
						<WarningCircle size={22} className="text-status-error" />
					) : state?.status === 'completed' ? (
						<CheckCircle size={22} />
					) : state?.status === 'failed' ? (
						<WarningCircle size={22} className="text-status-error" />
					) : (
						initials(device.name)
					)}
				</span>
				<span className="min-w-0 flex-1">
					<span className="block truncate text-sm font-medium">
						{device.name}
					</span>
					{/* What went wrong or needs attention is read in full; progress fits one line. */}
					<span
						role="status"
						className={`block text-xs ${isError || (needsPairing && !active) ? 'text-status-error' : 'text-ink-dull'} ${active ? 'truncate' : '[overflow-wrap:anywhere]'}`}
					>
						{caption()}
					</span>
					{state?.status === 'sending' && (
						<span
							role="progressbar"
							aria-label={t('wingdrop.sendingTo', {name: device.name})}
							aria-valuemin={0}
							aria-valuemax={100}
							aria-valuenow={percent}
							className="bg-app-line/50 mt-1.5 block h-1 overflow-hidden rounded-full"
						>
							<span className="bg-accent block h-full" style={{width: `${percent}%`}} />
						</span>
					)}
				</span>
				{canChoose &&
					(needsPairing ? (
						<ArrowsClockwise className="text-ink-dull size-4 shrink-0" />
					) : (
						<PaperPlaneTilt className="text-ink-dull size-4 shrink-0" />
					))}
			</button>
			{(state?.status === 'waiting' || state?.status === 'sending') && (
				<button
					type="button"
					aria-label={t('wingdrop.cancelSend', {name: device.name})}
					className="border-app-line hover:bg-app-hover shrink-0 rounded-lg border px-3 py-1.5 text-xs font-medium"
					onClick={() => onCancel(state.jobId)}
				>
					{t('common.cancel')}
				</button>
			)}
		</li>
	);
}
