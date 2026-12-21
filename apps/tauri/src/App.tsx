import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
	Shell,
	FloatingControls,
	PopoutInspector,
	QuickPreview,
	JobsScreen,
	Settings,
	PlatformProvider,
	AuxiliaryWindow,
	useTranslation,
} from "@wingdrive/interface";
import {
	WingbotProvider,
	WingbotLayout,
	ChatRoute,
	ConversationRoute,
	TasksRoute,
} from "@wingdrive/interface/Wingbot";
import { VoiceOverlay } from "@wingdrive/interface/windows/VoiceOverlay";
import {createMemoryRouter, Navigate, Outlet} from "react-router";
import {RouterProvider} from "react-router/dom";
import {
	WingDriveClient,
	TauriTransport,
	useSyncPreferencesStore,
} from "@wingdrive/ts-client";
import type { Event as CoreEvent } from "@wingdrive/ts-client";
import { useEffect, useState } from "react";
import { DragOverlay } from "./routes/DragOverlay";
import { ContextMenuWindow } from "./routes/ContextMenuWindow";
import { DragDemo } from "./components/DragDemo";
import { WingdropWindow } from "./routes/Wingdrop";
import { platform } from "./platform";
import { initializeContextMenuHandler } from "./contextMenu";
import { initializeKeybindGlobal } from "./keybinds";

function getInitialRoute() {
	const label = getCurrentWebviewWindow().label;

	if (label === "floating-controls") return "/floating-controls";
	if (label.startsWith("drag-overlay")) return "/drag-overlay";
	if (label.startsWith("context-menu")) return "/contextmenu";
	if (label.startsWith("drag-demo")) return "/drag-demo";
	// "spacedrop" is the pre-BRAND-002 label; restored window state can still use it.
	if (label.startsWith("wingdrop") || label.startsWith("spacedrop")) return "/wingdrop";
	if (label.startsWith("settings")) return "/settings";
	if (label.startsWith("inspector")) return "/inspector";
	if (label.startsWith("quick-preview")) return "/quick-preview";
	if (label.startsWith("job-manager")) return "/job-manager";
	// "spacebot" is the pre-BRAND-002 label; restored window state can still use it.
	if (label.startsWith("wingbot") || label.startsWith("spacebot")) return "/wingbot";
	if (label.startsWith("voice-overlay")) return "/voice-overlay";

	return "/";
}

function SettingsWindow() {
	const { t } = useTranslation("settings");
	const title = `WingDrive · ${t("title")}`;
	useEffect(() => {
		void getCurrentWebviewWindow().setTitle(title).catch((error) => {
			console.warn("Failed to set settings window title:", error);
		});
	}, [title]);
	return <Settings />;
}

function App() {
	const { t } = useTranslation("common");
	const [client, setClient] = useState<WingDriveClient | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [route, setRoute] = useState<string>(getInitialRoute);

	useEffect(() => {
		// React Scan disabled - too heavy for development
		// Uncomment if you need to debug render performance:
		if (import.meta.env.DEV) {
			// setTimeout(() => {
			// 	import("react-scan").then(({ scan }) => {
			// 		scan({ enabled: true, log: false });
			// 	});
			// }, 2000);
		}

		// Initialize Tauri native context menu handler
		initializeContextMenuHandler();

		// Initialize Tauri keybind handler
		initializeKeybindGlobal();

		// Prevent default context menu globally (except in context menu windows)
		const currentWindow = getCurrentWebviewWindow();
		const label = currentWindow.label;

		// Prevent default browser context menu globally (except in context menu windows)
		if (!label.startsWith("context-menu")) {
			const preventContextMenu = (e: Event) => {
				// Default behavior: prevent browser context menu
				// React's onContextMenu handlers can override this with their own preventDefault
				e.preventDefault();
			};
			document.addEventListener("contextmenu", preventContextMenu, {
				capture: false,
			});
		}

		// Set route based on window label
		setRoute(getInitialRoute());

		// Tell Tauri window is ready to be shown
		invoke("app_ready").catch(console.error);

		// Play startup sound
		// sounds.startup();

		let unsubscribePromise: Promise<() => void> | null = null;

		// Create Tauri-based client
		try {
			const transport = new TauriTransport(invoke, listen);
			const wingdrive = new WingDriveClient(transport);
			setClient(wingdrive);

			// Query current library ID from platform state (for popout windows)
			if (platform.getCurrentLibraryId) {
				platform
					.getCurrentLibraryId()
					.then((libraryId) => {
						if (libraryId) {
							wingdrive.setCurrentLibrary(libraryId, false); // Don't emit - already in sync
						}
					})
					.catch(() => {
						// Library not selected yet - this is fine for initial load
					});
			}

			// Listen for library-changed events via platform (emitted when library switches)
			if (platform.onLibraryIdChanged) {
				platform.onLibraryIdChanged((newLibraryId) => {
					wingdrive.setCurrentLibrary(newLibraryId, true); // DO emit - hooks need to know!
				});
			}

			// Subscribe to core events for auto-switching on synced library creation
			unsubscribePromise = wingdrive.subscribe((event: CoreEvent) => {
				// Check if this is a LibraryCreated event from sync
				if (
					typeof event === "object" &&
					"LibraryCreated" in event &&
					(event.LibraryCreated as any).source === "Sync"
				) {
					const { id, name } = event.LibraryCreated;

					// Check user preference for auto-switching
					const autoSwitchEnabled =
						useSyncPreferencesStore.getState().autoSwitchOnSync;

					if (autoSwitchEnabled) {
						console.log(
							`[Auto-Switch] Received synced library "${name}", switching...`,
						);

						// Switch to the new library via platform (syncs across all windows)
						if (platform.setCurrentLibraryId) {
							platform.setCurrentLibraryId(id).catch((err) => {
								console.error(
									"[Auto-Switch] Failed to switch library:",
									err,
								);
							});
						} else {
							// Fallback: just update the client
							wingdrive.setCurrentLibrary(id);
						}
					} else {
						console.log(
							`[Auto-Switch] Received synced library "${name}", but auto-switch is disabled`,
						);
					}
				}
			});

			// No global subscription needed - each useNormalizedCache creates its own filtered subscription
		} catch (err) {
			console.error("Failed to create client:", err);
			setError(err instanceof Error ? err.message : String(err));
		}

		return () => {
			if (unsubscribePromise) {
				unsubscribePromise.then((unsubscribe) => unsubscribe());
			}

			// Clean up all backend TCP connections to prevent connection leaks
			// This is especially important during development hot reloads
			invoke("cleanup_all_connections").catch((err) => {
				console.warn("Failed to cleanup connections:", err);
			});
		};
	}, []);

	// Routes that don't need the client
	if (route === "/floating-controls") {
		return <FloatingControls />;
	}

	if (route === "/drag-overlay") {
		return <DragOverlay />;
	}

	if (route === "/contextmenu") {
		return <ContextMenuWindow />;
	}

	if (route === "/drag-demo") {
		return <DragDemo />;
	}


	if (error) {
		console.log("Rendering error state");
		return (
			<div className="flex h-screen items-center justify-center bg-gray-950 text-white">
				<div className="text-center">
					<h1 className="text-2xl font-bold mb-4">{t("app.error")}</h1>
					<p className="text-red-400">{error}</p>
				</div>
			</div>
		);
	}

	if (!client) {
		console.log("Rendering loading state");
		return (
			<div className="flex h-screen items-center justify-center bg-gray-950 text-white">
				<div className="text-center">
					<div className="animate-pulse text-xl">
						{t("app.initializing")}
					</div>
					<p className="text-gray-400 text-sm mt-2">
						{t("app.checkConsole")}
					</p>
				</div>
			</div>
		);
	}

	console.log("Rendering Interface with client");

	// Route to different UIs based on window type
	if (route === "/settings") {
		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client}>
					<SettingsWindow />
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/inspector") {
		// Traffic-light inset only applies on macOS; native decorations cover the
		// top on Linux/Windows, where that padding + drag region were dead space.
		const isMacOS = window.navigator.userAgent.includes("Mac");
		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client}>
					<div
						className={
							isMacOS
								? "h-screen bg-app overflow-hidden pt-[52px]"
								: "h-screen bg-app overflow-hidden"
						}
					>
						{isMacOS && (
							<div
								data-tauri-drag-region
								className="absolute inset-x-0 top-0 h-[52px] z-50"
							/>
						)}
						<PopoutInspector />
					</div>
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/wingdrop") {
		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client} requireDaemon={false}>
					<WingdropWindow />
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/quick-preview") {
		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client}>
					<div className="h-screen bg-app overflow-hidden">
						<QuickPreview />
					</div>
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/job-manager") {
		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client}>
					<div className="h-screen bg-app overflow-hidden rounded-[10px] border border-transparent frame">
						<JobsScreen />
					</div>
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/wingbot") {
		const wingbotRouter = createMemoryRouter(
			[
				{
					path: "/wingbot",
					element: (
						<WingbotProvider>
							<Outlet />
						</WingbotProvider>
					),
					children: [
						{
							index: true,
							element: <Navigate to="/wingbot/chat" replace />,
						},
						{
							element: <WingbotLayout />,
							children: [
								{
									path: "chat",
									children: [
										{index: true, element: <ChatRoute />},
										{path: "new", element: <ChatRoute />},
										{path: "conversation/*", element: <ConversationRoute />},
									],
								},
								{path: "tasks", element: <TasksRoute />},
							],
						},
					],
				},
			],
			{
				initialEntries: ["/wingbot"],
			}
		);

		return (
			<PlatformProvider platform={platform}>
				<AuxiliaryWindow client={client}>
					<div className="h-screen overflow-hidden bg-app rounded-[10px] border border-transparent frame">
						<RouterProvider router={wingbotRouter} />
					</div>
				</AuxiliaryWindow>
			</PlatformProvider>
		);
	}

	if (route === "/voice-overlay") {
		return (
			<PlatformProvider platform={platform}>
				<VoiceOverlay />
			</PlatformProvider>
		);
	}

	return (
		<PlatformProvider platform={platform}>
			<Shell client={client} />
		</PlatformProvider>
	);
}

export default App;
