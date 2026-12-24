import { ShinyButton } from "@wingdrive/primitives";
import { WingDriveProvider } from "../contexts/WingDriveContext";
import { useLibraries } from "../hooks/useLibraries";
import { useAllEvents } from "../hooks/useEvent";
import { useState } from "react";
import type { WingDriveClient } from "../contexts/WingDriveContext";
import { ReactQueryDevtools } from "@tanstack/react-query-devtools";
import { usePlatform } from "../contexts/PlatformContext";
import { i18n, useTranslation } from "../i18n";

// Type for library info (will be properly typed later)
interface LibraryInfo {
	id: string;
	name: string;
	path?: string;
	stats?: {
		total_files?: number;
		total_size?: number;
		location_count?: number;
	};
}

interface AppProps {
	client: WingDriveClient;
}

function LibrariesView() {
	const { t } = useTranslation("dialogs");
	const { data: librariesRaw, isLoading, error, refetch } = useLibraries(true);
	const libraries = librariesRaw as LibraryInfo[] | undefined;
	const [lastEvent, setLastEvent] = useState<any>(null);
	const [eventCount, setEventCount] = useState(0);
	const [windowError, setWindowError] = useState<string | null>(null);

	const platform = usePlatform();

	// Listen to all core events
	useAllEvents((event) => {
		setLastEvent(event);
		setEventCount((c) => c + 1);
	});

	async function openWindow(windowType: string, params?: any) {
		try {
			setWindowError(null);
			if (!platform.showWindow) {
				throw new Error(
				i18n.t("dialogs:demo.windowUnavailable"),
				);
			}

			const windowDef =
				windowType === "Settings"
					? { type: "Settings", page: params }
					: { type: windowType, ...params };

			await platform.showWindow(windowDef);
		setLastEvent({ success: i18n.t("dialogs:demo.windowOpened"), type: windowType });
		} catch (err) {
			const errMsg = err instanceof Error ? err.message : String(err);
			setWindowError(errMsg);
		setLastEvent({ error: i18n.t("dialogs:demo.windowOpenFailed"), message: errMsg });
		}
	}

	const status = isLoading ? "connecting" : error ? "error" : "connected";

	return (
		<div className="h-screen bg-app text-ink overflow-hidden flex flex-col">
			{/* Header */}
			<div className="border-b border-app-line bg-app-box/50 backdrop-blur">
				<div className="px-6 py-4">
					<div className="flex items-center justify-between">
						<div>
							<h1 className="text-2xl font-bold">
								WingDrive V2
							</h1>
							<p className="text-sm text-ink-dull">
								{t("demo.subtitle")}
							</p>
						</div>
						<div className="flex items-center gap-2">
							<div
								className={`w-2 h-2 rounded-full ${
									status === "connecting"
										? "bg-status-warning animate-pulse"
										: status === "connected"
											? "bg-status-success"
											: "bg-status-error"
								}`}
							/>
							<span className="text-xs text-ink-dull">
								{status === "connected"
							? t("daemon.connected")
									: status === "error"
							? t("common.error")
							: t("common.loading")}
							</span>
						</div>
					</div>
				</div>
			</div>

			{/* Main Content */}
			<div className="flex-1 overflow-y-auto">
				<div className="max-w-6xl mx-auto p-6 space-y-6">
					{/* Libraries Grid */}
					{status === "connected" && libraries && (
						<div>
							<h2 className="text-lg font-semibold mb-4">
{t("demo.libraries")}
							</h2>
							<div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
								{libraries.length === 0 ? (
									<div className="col-span-full bg-app-box rounded-lg p-8 border border-app-line text-center">
										<p className="text-ink-dull">
{t("demo.noLibraries")}
										</p>
									</div>
								) : (
									libraries.map((lib: LibraryInfo) => (
										<div
											key={lib.id}
											className="bg-app-box rounded-lg p-4 border border-app-line hover:border-ink-faint/50 transition-colors"
										>
											<h3 className="font-semibold mb-3">
												{lib.name}
											</h3>
											<div className="space-y-2 text-sm">
												<div className="flex justify-between text-ink-dull">
<span>{t("demo.files")}</span>
													<span className="text-ink">
														{lib.stats?.total_files?.toLocaleString() ||
															0}
													</span>
												</div>
												<div className="flex justify-between text-ink-dull">
<span>{t("demo.size")}</span>
													<span className="text-ink">
														{formatBytes(
															lib.stats
																?.total_size ||
																0,
														)}
													</span>
												</div>
												{lib.path && (
													<div className="pt-2 border-t border-app-line">
														<p
															className="text-xs text-ink-faint truncate"
															title={lib.path}
														>
															{lib.path}
														</p>
													</div>
												)}
											</div>
										</div>
									))
								)}
							</div>
						</div>
					)}

					{/* Events Section */}
					<div>
						<div className="flex items-center justify-between mb-4">
							<h2 className="text-lg font-semibold">
{t("demo.liveEvents")}
							</h2>
							<span className="text-xs bg-app-box px-2 py-1 rounded-full">
{t("demo.eventsReceived", { count: eventCount })}
							</span>
						</div>
						<div className="bg-app-box rounded-lg border border-app-line p-4">
							{lastEvent ? (
								<pre className="text-xs text-ink-dull overflow-auto max-h-48 font-mono">
									{JSON.stringify(lastEvent, null, 2)}
								</pre>
							) : (
								<p className="text-ink-faint text-sm text-center py-4">
{t("demo.waitingForEvents")}
								</p>
							)}
						</div>
					</div>

					{/* Window Controls */}
					<div>
						<h2 className="text-lg font-semibold mb-4">
{t("demo.windowManagement")}
						</h2>
						<div className="grid grid-cols-2 md:grid-cols-4 gap-3">
							<ShinyButton
								onClick={() => refetch()}
								disabled={isLoading}
							>
{t("common.refresh")}
							</ShinyButton>
							<ShinyButton
								onClick={() =>
									openWindow("Settings", "general")
								}
							>
{t("demo.settings")}
							</ShinyButton>
							<ShinyButton
								onClick={() =>
									openWindow("Inspector", {
										item_id: "test-123",
									})
								}
							>
{t("demo.inspector")}
							</ShinyButton>
							<ShinyButton
								onClick={() => openWindow("FloatingControls")}
							>
{t("demo.floatingControls")}
							</ShinyButton>
						</div>
						{windowError && (
							<div className="mt-3 bg-status-error/10 border border-status-error/30 rounded-lg p-3">
								<p className="text-status-error text-sm">
									{windowError}
								</p>
							</div>
						)}
					</div>
				</div>
			</div>

			{error && (
				<div className="absolute inset-0 bg-black/50 backdrop-blur flex items-center justify-center">
					<div className="bg-app-box rounded-lg p-6 border border-status-error/30 max-w-md">
						<h2 className="text-xl font-bold mb-2 text-status-error">
{t("common.error")}
						</h2>
						<p className="text-sm text-ink-dull">{error.message}</p>
					</div>
				</div>
			)}
		</div>
	);
}

export function DemoWindow({ client }: AppProps) {
	return (
		<WingDriveProvider client={client}>
			<LibrariesView />
			<ReactQueryDevtools
				initialIsOpen={false}
				buttonPosition="bottom-right"
			/>
		</WingDriveProvider>
	);
}

function formatBytes(bytes: number): string {
	if (bytes === 0) return "0 B";
	const k = 1024;
	const sizes = ["B", "KB", "MB", "GB", "TB"];
	const i = Math.floor(Math.log(bytes) / Math.log(k));
	return `${(bytes / Math.pow(k, i)).toFixed(1)} ${sizes[i]}`;
}
