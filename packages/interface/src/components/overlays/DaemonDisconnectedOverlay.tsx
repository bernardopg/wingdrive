import { useState, useEffect } from "react";
import { motion, AnimatePresence } from "framer-motion";
import { Copy } from "@phosphor-icons/react";
import {
	STARTUP_TIMEOUT_MS,
	formatExitCode,
	formatSignal,
	isMissingDll,
	useDaemonStatus,
} from "../../hooks/useDaemonStatus";
import { Button } from "@wingdrive/primitives";
import folderIcon from "@wingdrive/assets/icons/FolderNoSpace.webp";
import { useTranslation } from "../../i18n";
import { ThemedIcon } from "../ThemedIcon";

function CLICommand({
	command,
	description,
}: {
	command: string;
	description: string;
}) {
	const { t } = useTranslation("dialogs");
	const copyToClipboard = () => {
		navigator.clipboard.writeText(command);
	};

	return (
		<div className="group relative rounded-md px-3 py-2">
			<code className="text-xs text-link">{command}</code>
			<p className="mt-1 text-xs text-ink-dull">{description}</p>
			<button
				onClick={copyToClipboard}
				className="absolute right-2 top-2 rounded p-1 opacity-0 transition-opacity hover:bg-app-hover group-hover:opacity-100"
				title={t("daemon.copyToClipboard")}
			>
				<Copy className="size-3 text-symbol" weight="bold" />
			</button>
		</div>
	);
}

export function DaemonDisconnectedOverlay({
	forceShow = false,
	daemonStatus,
}: {
	forceShow?: boolean;
	daemonStatus: ReturnType<typeof useDaemonStatus>;
}) {
	const { t } = useTranslation("dialogs");
	const {
		isConnected,
		isChecking,
		isInstalled,
		startDaemon,
		installAndStartDaemon,
		uninstallDaemon,
		startupTimedOut,
		startupFailed,
		lastError,
		exitCode,
		exitSignal,
		logsFolder,
		canOpenLogsFolder,
		openLogsFolder,
	} = daemonStatus;
	const [installAsService, setInstallAsService] = useState(isInstalled);

	// Update checkbox when installation state changes
	useEffect(() => {
		setInstallAsService(isInstalled);
	}, [isInstalled]);

	const shouldShow = forceShow || !isConnected;

	return (
		<AnimatePresence>
			{shouldShow && (
				<motion.div
					initial={{ opacity: 0 }}
					animate={{ opacity: 1 }}
					exit={{ opacity: 0 }}
					transition={{ duration: 0.2 }}
					className="fixed inset-0 z-[9999] flex items-center justify-center backdrop-blur-lg bg-black/50"
				>
					<div className="fixed right-4 top-4 flex items-center gap-2">
						<div className="flex items-center gap-2 rounded-full border border-app-line bg-app-box px-3 py-1.5 text-xs font-medium">
							<div
								className={`size-2 rounded-full ${
									isChecking
										? "bg-status-warning"
										: isConnected
											? "bg-status-success"
											: "bg-status-error"
								} animate-pulse`}
							/>
							<span className="text-ink-dull">
								{isChecking
					? t("daemon.starting")
									: isConnected
					? t("daemon.connected")
					: t("daemon.disconnected")}
							</span>
						</div>

						<div className="flex items-center gap-2 rounded-full border border-app-line bg-app-box px-3 py-1.5 text-xs font-medium">
							<div
								className={`size-2 rounded-full ${
									isInstalled ? "bg-accent" : "bg-ink-faint"
								}`}
							/>
							<span className="text-ink-dull">
				{isInstalled ? t("daemon.persistent") : t("daemon.temporary")}
							</span>
						</div>
					</div>

					<div className="flex max-w-4xl gap-8 rounded-lg border border-app-line bg-app-box p-8 shadow-2xl">
						<div className="flex flex-1 flex-col items-center justify-center gap-6 px-12">
							<ThemedIcon
								src={folderIcon}
				alt={t("daemon.folderIconAlt")}
								className="size-32 select-none"
								draggable={false}
							/>

							<div className="flex flex-col items-center gap-2 text-center">
								<h1 className="text-2xl font-bold text-ink">
									{startupTimedOut || startupFailed
					? t("daemon.didNotStart")
					: t("daemon.disconnectedTitle")}
								</h1>
								{startupTimedOut && (
									<p
										role="alert"
										className="max-w-xs text-sm leading-relaxed text-ink"
									>
						{t("daemon.startupTimeout", { seconds: Math.round(STARTUP_TIMEOUT_MS / 1000) })}
									</p>
								)}
								{exitCode !== null && (
									<p
										role="alert"
										className="max-w-xs text-sm leading-relaxed text-status-error"
									>
										{isMissingDll(exitCode)
											? t("daemon.exitedMissingDll", { code: formatExitCode(exitCode) })
											: t("daemon.exitedWithCode", { code: formatExitCode(exitCode) })}
									</p>
								)}
								{exitSignal !== null && (
									<p
										role="alert"
										className="max-w-xs text-sm leading-relaxed text-status-error"
									>
										{t("daemon.exitedBySignal", { signal: formatSignal(exitSignal) })}
									</p>
								)}
								{(startupTimedOut || startupFailed) && logsFolder && (
									<p className="max-w-xs break-all text-xs leading-relaxed text-ink-dull">
										{t("daemon.logsFolder", { path: logsFolder })}
									</p>
								)}
								{lastError && (
									<p
										role="alert"
										className="max-w-xs text-sm leading-relaxed text-status-error"
									>
										{t("daemon.actionFailed", { error: lastError })}
									</p>
								)}
								<p className="max-w-xs text-sm leading-relaxed text-ink-dull">
					{t("daemon.requiredDescription")}
								</p>
							</div>

							<div className="flex flex-col items-center gap-3">
								<label className="flex cursor-pointer items-center gap-2 text-sm text-ink">
									<input
										type="checkbox"
										checked={installAsService}
										onChange={async (e) => {
											const shouldInstall =
												e.target.checked;
											setInstallAsService(shouldInstall);

											if (shouldInstall) {
												const success =
													await installAndStartDaemon();
												if (!success) {
													setInstallAsService(false);
												}
											} else if (!(await uninstallDaemon())) {
												setInstallAsService(true);
											}
										}}
										className="size-4 cursor-pointer rounded border-app-line bg-app accent-accent"
									/>
					<span>{t("daemon.installPersistent")}</span>
								</label>

								<div className="flex items-center gap-2">
					{canOpenLogsFolder ? (
						<Button variant="gray" onClick={openLogsFolder}>
							{t("daemon.openLogsFolder")}
						</Button>
					) : (
						<Button variant="gray">{t("common.help")}</Button>
					)}
									<Button
										onClick={startDaemon}
										disabled={isChecking}
										variant="accent"
									>
										{isChecking
						? t("daemon.startingDaemon")
						: t("daemon.restart")}
									</Button>
								</div>
							</div>
						</div>

						<div className="flex w-80 flex-col gap-3 rounded-lg border border-app-line p-4">
							<span className="text-xs font-medium text-ink-dull">
							{t("daemon.cliCommands")}
							</span>

							<div className="space-y-2">
								<CLICommand
									command="wing start"
					description={t("daemon.startBackground")}
								/>
								<CLICommand
									command="wing start --foreground"
					description={t("daemon.startForeground")}
								/>
								<CLICommand
									command="wing stop"
					description={t("daemon.stopGracefully")}
								/>
								<CLICommand
									command="wing restart"
					description={t("daemon.restart")}
								/>
								<CLICommand
									command="wing daemon install"
					description={t("daemon.installOnLogin")}
								/>
							</div>
						</div>
					</div>
				</motion.div>
			)}
		</AnimatePresence>
	);
}
