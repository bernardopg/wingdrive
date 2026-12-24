import {
	ArrowsClockwise,
	CheckCircle,
	HourglassMedium,
	Pause,
	DownloadSimple,
	PaperPlaneTilt,
	Spinner,
	FilePlus,
	Users,
	WarningCircle,
	X
} from '@phosphor-icons/react';
import type {Device, WingdropOutgoing} from '@wingdrive/ts-client';
import {toast} from '@wingdrive/primitives';
import {useEffect, useRef, useState, type DragEvent, type MouseEvent} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useTranslation} from '../i18n';
import {pairAgain} from '../components/Devices/pairAgain';
import {DeviceMenuButton} from '../components/Devices/DeviceMenuButton';
import {useDeviceActions} from '../components/Devices/useDeviceActions';
import {describeDevice, type DeviceState} from '../components/Devices/useDeviceHealth';
import {usePickFiles} from '../components/Wingdrop/filesToSend';
import {WingdropHistory} from '../components/Wingdrop/History';
import {IncomingDrops} from '../components/Wingdrop/IncomingDrops';
import {TrustedDevices} from '../components/Wingdrop/TrustedDevices';
import {sentFraction, useOutgoingDrops, useTimeLeft} from '../components/Wingdrop/useDrops';
import {describeSentDrop} from '../components/Wingdrop/wingdropErrors';
import {
	usePairedDevices,
	useWingdrop,
	type WingdropOutcome,
	type WingdropStage
} from '../routes/explorer/hooks/useWingdrop';
import {targetToUrl} from '../routes/explorer/context';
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
	if (drop.state === 'sending' || drop.state === 'paused') {
		return {status: drop.state, jobId, fraction: sentFraction(drop)};
	}
	const error = describeSentDrop(drop);
	return error ? {status: 'failed', error} : {status: 'cancelled'};
}

/** Whether the drop has not ended, so the device takes no other one from here. */
function isActive(state: SendState | undefined) {
	return state?.status === 'offering' || canCancel(state);
}

/** Whether the drop has a job to stop. */
function canCancel(state: SendState | undefined): state is WingdropStage & SendState {
	return state?.status === 'waiting' || state?.status === 'sending' || state?.status === 'paused';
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
	const {paired, isLoading, isSuccess} = usePairedDevices();
	const [chosen, setChosen] = useState<Mode>();
	// Paired devices and their offers come first; without any, a transfer that needs no pairing.
	// Decided once, so that a device paired later does not take away what is being typed.
	const first = useRef<Mode>(undefined);
	if (isSuccess) first.current ??= paired.length > 0 ? 'paired' : 'send';
	const mode = nearby ? (chosen ?? first.current ?? 'send') : 'paired';
	// Stays mounted once seen, so files dropped on it are not lost.
	const pairedMounted = useRef(false);
	if (mode === 'paired') pairedMounted.current = true;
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
						className="text-link size-5"
					/>
					Wingdrop
				</h1>
				{onClose && (
					<button
						type="button"
						className="text-symbol hover:bg-app-hover rounded-md p-1.5"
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
									onClick={() => setChosen(value)}
									className={`flex items-center justify-center gap-2 rounded-lg px-1 py-2 text-sm font-medium disabled:opacity-50 ${mode === value ? 'bg-accent text-accent-ink shadow-sm' : 'text-ink-dull hover:bg-app-hover'}`}
								>
									<Icon
										className={`hidden size-4 sm:block ${mode === value ? '' : 'text-symbol'}`}
										weight="bold"
									/>
									{t(`nearby.${value}`)}
								</button>
							))}
						</div>
					)}
					{nearby && mode !== 'paired' && (chosen || !isLoading) && (
						<NearbyTransfer
							key={mode}
							mode={mode}
							api={nearby}
							onBusy={setBusy}
						/>
					)}
					<div hidden={mode !== 'paired'}>
						{pairedMounted.current && <PairedDevices />}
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
	const pickFiles = usePickFiles();
	const actions = useDeviceActions({
		onSend: (device) => void choose(device),
		onBrowse: (device) => {
			if (platform.showWindow) {
				platform
					.showWindow({type: 'Device', device_id: device.id})
					.catch((error: unknown) => console.error('Failed to open the device:', error));
			} else window.open(targetToUrl({type: 'view', view: 'device', id: device.id}), '_blank');
		}
	});
	const {stateOf: healthOf} = actions;
	/** Files dropped on the window; they go to the next device chosen. */
	const [dropped, setDropped] = useState<string[]>([]);
	const [dragging, setDragging] = useState(false);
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
		if (!health.isConnected || isActive(stateOf(device.id))) return;
		let files = dropped;
		if (files.length === 0) {
			try {
				files = await pickFiles(t('wingdrop.chooseFiles', {name: device.name}));
			} catch (error) {
				toast.error(t('wingdrop.pickFailed', {error: error instanceof Error ? error.message : String(error)}));
				return;
			}
		}
		if (files.length === 0) return;
		setDropped([]);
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

	useEffect(() => {
		const subscribe = platform.onExternalFileDrop;
		if (!subscribe) return;
		let stopped = false;
		let unlisten: (() => void) | undefined;
		void subscribe((event) => {
			if (stopped || event.type === 'over') return;
			setDragging(event.type === 'enter');
			if (event.type === 'drop') setDropped(event.paths);
		}).then((stop) => {
			if (stopped) stop();
			else unlisten = stop;
		});
		return () => {
			stopped = true;
			unlisten?.();
		};
	}, [platform]);

	// A browser gives the content of a dropped file and no path the server could read. Without
	// this it would leave the page to show the file.
	const inBrowser = !platform.onExternalFileDrop;
	const refuseDrop = (event: DragEvent) => {
		event.preventDefault();
		if (event.type === 'drop') toast.info(t('wingdrop.noUpload'));
	};

	return (
		<div
			className="space-y-3"
			onDragOver={inBrowser ? refuseDrop : undefined}
			onDrop={inBrowser ? refuseDrop : undefined}
		>
			<IncomingDrops />
			<div className="border-app-line bg-app-box rounded-xl border p-5">
				{devices.length === 0 ? (
					<div className="py-6 text-center">
						<Users size={40} className="text-symbol mx-auto mb-3" />
						<h2 className="font-semibold">{t('wingdrop.noDevices')}</h2>
						<p className="text-ink-dull mx-auto mt-2 max-w-xs text-sm">
							{t('wingdrop.pairFirst')}
						</p>
					</div>
				) : (
					<>
						{dropped.length > 0 ? (
							<div className="bg-accent/10 mb-3 flex items-center gap-2 rounded-lg px-3 py-2 text-sm">
								<FilePlus size={18} className="text-link shrink-0" aria-hidden="true" />
								<span role="status" className="min-w-0 flex-1">
									{t('wingdrop.dropped', {count: dropped.length})}
								</span>
								<button
									type="button"
									onClick={() => setDropped([])}
									className="border-app-line hover:bg-app-hover shrink-0 rounded-lg border px-3 py-1.5 text-xs font-medium"
								>
									{t('common.cancel')}
								</button>
							</div>
						) : (
							<p className="text-ink-dull mb-3 text-sm">
								{t(dragging ? 'wingdrop.dropHere' : 'wingdrop.pickDevice')}
								{inBrowser && <span className="mt-1 block">{t('wingdrop.noUpload')}</span>}
							</p>
						)}
						<ul className="space-y-1">
							{devices.map((device) => (
								<SendTarget
									key={device.id}
									device={device}
									health={healthOf(device)}
									state={stateOf(device.id)}
									onChoose={() => void choose(device)}
									onMenu={actions.onMenuButton(device)}
									onContextMenu={actions.onContextMenu(device)}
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
			<WingdropHistory />
		</div>
	);
}

function SendTarget({
	device,
	health,
	state,
	onChoose,
	onMenu,
	onContextMenu,
	onCancel
}: {
	device: Device;
	/** Choosing a device whose pairing is broken pairs again. */
	health: DeviceState;
	state?: SendState;
	onChoose: () => void;
	onMenu: (event: MouseEvent<HTMLElement>) => void;
	onContextMenu: (event: MouseEvent) => void;
	onCancel: (jobId: string) => void;
}) {
	const {t} = useTranslation('dialogs');
	const active = isActive(state);
	const {needsPairing} = health;
	const canChoose = (health.isConnected || needsPairing) && !active;
	const percent = state?.status === 'sending' || state?.status === 'paused' ? Math.round(state.fraction * 100) : 0;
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
			case 'paused':
				return health.isConnected
					? t('wingdrop.pausedAt', {percent})
					: t('wingdrop.pausedAway', {name: device.name, percent});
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
		<li className="flex items-center gap-2" onContextMenu={onContextMenu}>
			<button
				type="button"
				disabled={!canChoose}
				className={`hover:enabled:bg-app-hover focus-visible:ring-accent flex min-w-0 flex-1 items-center gap-3 rounded-lg p-2 text-left outline-none focus-visible:ring-2 ${active ? '' : 'disabled:opacity-60'}`}
				onClick={onChoose}
			>
				<span className="text-link bg-accent/10 flex size-10 shrink-0 items-center justify-center rounded-full font-semibold">
					{state?.status === 'waiting' ? (
						<HourglassMedium size={20} />
					) : state?.status === 'paused' ? (
						<Pause size={20} />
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
					{(state?.status === 'sending' || state?.status === 'paused') && (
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
						<ArrowsClockwise className="text-symbol size-4 shrink-0" />
					) : (
						<PaperPlaneTilt className="text-symbol size-4 shrink-0" />
					))}
			</button>
			{canCancel(state) && (
				<button
					type="button"
					aria-label={t('wingdrop.cancelSend', {name: device.name})}
					className="border-app-line hover:bg-app-hover shrink-0 rounded-lg border px-3 py-1.5 text-xs font-medium"
					onClick={() => onCancel(state.jobId)}
				>
					{t('common.cancel')}
				</button>
			)}
			<DeviceMenuButton name={device.name} onClick={onMenu} className="text-symbol hover:bg-app-hover" />
		</li>
	);
}
