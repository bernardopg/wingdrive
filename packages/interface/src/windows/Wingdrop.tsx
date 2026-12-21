import {
	CheckCircle,
	DownloadSimple,
	PaperPlaneTilt,
	Spinner,
	Users,
	WarningCircle,
	X
} from '@phosphor-icons/react';
import type {Device} from '@wingdrive/ts-client';
import {useMemo, useState} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useTranslation} from '../i18n';
import {useWingdrop} from '../routes/explorer/hooks/useWingdrop';
import {NearbyTransfer} from './NearbyTransfer';

interface WingdropProps {
	onClose?: () => void;
}

type SendState =
	| {status: 'sending'}
	| {status: 'completed'}
	| {status: 'cancelled'}
	| {status: 'failed'; error: string};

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
	const {paired, sendPaths} = useWingdrop();
	const [states, setStates] = useState<Record<string, SendState>>({});

	const devices = useMemo(
		() =>
			[...paired].sort(
				(a, b) => Number(b.is_connected) - Number(a.is_connected)
			),
		[paired]
	);

	const choose = async (device: Device) => {
		if (!device.is_connected || !platform.openFilePickerDialog) return;
		if (states[device.id]?.status === 'sending') return;
		const picked = await platform.openFilePickerDialog({
			title: t('wingdrop.chooseFiles', {name: device.name}),
			multiple: true
		});
		const files = (
			Array.isArray(picked) ? picked : picked ? [picked] : []
		).filter(Boolean);
		if (files.length === 0) return;
		setStates((s) => ({...s, [device.id]: {status: 'sending'}}));
		const outcome = await sendPaths(
			device,
			// The daemon resolves the `local` slug to this device.
			files.map((path) => ({Physical: {device_slug: 'local', path}}))
		);
		setStates((s) => ({...s, [device.id]: outcome}));
	};

	const caption = (device: Device) => {
		const state = states[device.id];
		if (state?.status === 'sending') return t('wingdrop.sending');
		if (state?.status === 'completed') return t('wingdrop.delivered');
		if (state?.status === 'cancelled') return t('wingdrop.notDelivered');
		if (state?.status === 'failed') return state.error;
		return t(device.is_connected ? 'wingdrop.online' : 'wingdrop.offline');
	};

	return (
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
					{devices.map((device) => {
						const state = states[device.id];
						return (
							<button
								key={device.id}
								type="button"
								disabled={
									!device.is_connected ||
									state?.status === 'sending'
								}
								className="hover:enabled:bg-app-hover flex w-full items-center gap-3 rounded-lg p-2 text-left disabled:opacity-60"
								onClick={() => void choose(device)}
							>
								<span className="text-accent bg-accent/10 flex size-10 shrink-0 items-center justify-center rounded-full font-semibold">
									{state?.status === 'sending' ? (
										<Spinner
											className="animate-spin"
											size={20}
										/>
									) : state?.status === 'completed' ? (
										<CheckCircle size={22} />
									) : state?.status === 'failed' ? (
										<WarningCircle
											size={22}
											className="text-status-error"
										/>
									) : (
										initials(device.name)
									)}
								</span>
								<span className="min-w-0 flex-1">
									<span className="block truncate text-sm font-medium">
										{device.name}
									</span>
									<span
										className="text-ink-dull block truncate text-xs"
										title={caption(device)}
									>
										{caption(device)}
									</span>
								</span>
								{device.is_connected && (
									<PaperPlaneTilt className="text-ink-dull size-4" />
								)}
							</button>
						);
					})}
				</>
			)}
		</div>
	);
}
