import { fileDisplayName } from "@wingdrive/ts-client";
import { createPortal } from "react-dom";
import { motion, AnimatePresence } from "framer-motion";
import { X, ArrowLeft, ArrowRight, Info, Play, Pause } from "@phosphor-icons/react";
import { useEffect, useState, useMemo, useRef } from "react";
import { ContentRenderer } from "./ContentRenderer";
import { MetadataPanel } from "./MetadataPanel";
import {
	VideoControls,
	type VideoControlsState,
	type VideoControlsCallbacks,
} from "./VideoControls";
import { TopBarPortal, TopBarItem } from "../../TopBar";
import { getContentKind } from "@wingdrive/ts-client";
import { useExplorer } from "../../routes/explorer/context";
import { isInputFocused } from "../../util/keybinds";
import { useTranslation } from "../../i18n";

interface QuickPreviewFullscreenProps {
	fileId: string;
	isOpen: boolean;
	onClose: () => void;
	onNext?: () => void;
	onPrevious?: () => void;
	hasPrevious?: boolean;
	hasNext?: boolean;
	sidebarWidth?: number;
	inspectorWidth?: number;
}

const PREVIEW_LAYER_ID = "quick-preview-layer";

/** Kept in sync with MetadataPanel so the content area can make room for it. */
const METADATA_PANEL_WIDTH = 300;

export function QuickPreviewFullscreen({
	fileId,
	isOpen,
	onClose,
	onNext,
	onPrevious,
	hasPrevious,
	hasNext,
	sidebarWidth = 0,
	inspectorWidth = 0,
}: QuickPreviewFullscreenProps) {
	const { t } = useTranslation("inspector");
	const [portalTarget, setPortalTarget] = useState<HTMLElement | null>(null);
	const [isZoomed, setIsZoomed] = useState(false);
	const [videoControlsState, setVideoControlsState] =
		useState<VideoControlsState | null>(null);
	const [showVideoControls, setShowVideoControls] = useState(false);
	const [videoCallbacks, setVideoCallbacks] =
		useState<VideoControlsCallbacks | null>(null);
	const [showMetadata, setShowMetadata] = useState(false);
	const [isSlideshow, setIsSlideshow] = useState(false);
	const { currentFiles } = useExplorer();

	// Zoom is per-file, but the metadata panel stays open across navigation so
	// browsing a folder with details visible doesn't flicker on every step.
	useEffect(() => {
		setIsZoomed(false);
	}, [fileId]);

	// Read through a ref so re-renders from the parent don't restart the timer.
	const onNextRef = useRef(onNext);
	useEffect(() => {
		onNextRef.current = onNext;
	}, [onNext]);

	// Auto-advance while slideshow is active
	useEffect(() => {
		if (!isSlideshow || !hasNext) return;
		const timer = setInterval(() => onNextRef.current?.(), 3000);
		return () => clearInterval(timer);
	}, [isSlideshow, hasNext]);

	// Stop the slideshow at the last item and when the preview closes
	useEffect(() => {
		if ((!hasNext || !isOpen) && isSlideshow) {
			setIsSlideshow(false);
		}
	}, [hasNext, isOpen, isSlideshow]);

	// Get file directly from currentFiles - instant, no network request
	const file = useMemo(
		() => currentFiles.find((f) => f.id === fileId) ?? null,
		[currentFiles, fileId],
	);

	// No query needed - files are already loaded by the explorer views
	const isLoading = false;
	const error = null as Error | null;

	// Find portal target on mount
	useEffect(() => {
		const target = document.getElementById(PREVIEW_LAYER_ID);
		setPortalTarget(target);
	}, []);

	useEffect(() => {
		if (!isOpen) return;

		const handleKeyDown = (e: KeyboardEvent) => {
			// Typing in the tag search or any other field must not close the preview.
			if (isInputFocused()) return;

			// Escape peels one layer at a time: metadata panel first, then the preview.
			if (e.code === "Escape" && showMetadata) {
				e.preventDefault();
				e.stopImmediatePropagation();
				setShowMetadata(false);
				return;
			}

			// Only handle close events - let Explorer handle navigation
			if (e.code === "Escape" || e.code === "Space") {
				e.preventDefault();
				e.stopImmediatePropagation();
				onClose();
			}
		};

		window.addEventListener("keydown", handleKeyDown, { capture: true });
		return () =>
			window.removeEventListener("keydown", handleKeyDown, {
				capture: true,
			});
	}, [isOpen, onClose, showMetadata]);

	// Get background style based on content type
	const getBackgroundClass = () => {
		if (!file) return "bg-app/95";

		switch (getContentKind(file)) {
			case "video":
				return "bg-black";
			case "audio":
				return "audio-gradient";
			case "image":
				return "bg-black/95";
			case "mesh":
				return "bg-black/90";
			default:
				return "bg-app/95";
		}
	};

	// Video, images and meshes sit on black in every theme; everything else follows the theme.
	const overMedia =
		!!file &&
		["video", "image", "mesh"].includes(getContentKind(file) ?? "");
	const chromeHover = overMedia
		? "hover:bg-white/10 hover:text-white"
		: "hover:bg-app-hover hover:text-ink";
	const chromeIdle = overMedia ? "text-white/70" : "text-symbol";
	const chromeActive = overMedia
		? "bg-white/15 text-white"
		: "bg-app-selected text-symbol-active";
	const hintKey = overMedia ? "text-white/70" : "text-ink";

	// Memoize TopBarItem children to prevent infinite re-renders
	const navigationButtons = useMemo(
		() => (
			<div className="flex items-center gap-2">
				<button
					onClick={onPrevious}
					disabled={!hasPrevious}
					className={`rounded-md p-1.5 transition-colors disabled:opacity-30 ${chromeIdle} ${chromeHover}`}
				>
					<ArrowLeft size={16} weight="bold" />
				</button>
				<button
					onClick={onNext}
					disabled={!hasNext}
					className={`rounded-md p-1.5 transition-colors disabled:opacity-30 ${chromeIdle} ${chromeHover}`}
				>
					<ArrowRight size={16} weight="bold" />
				</button>
				<div className={`h-4 w-px mx-1 ${overMedia ? "bg-white/20" : "bg-app-line"}`} />
			</div>
		),
		[onPrevious, onNext, hasPrevious, hasNext, overMedia]
	);

	const filenameDisplay = useMemo(
		() => (
			<div className={`truncate text-sm font-medium ${overMedia ? "text-white/90" : "text-ink"}`}>
				{file ? fileDisplayName(file) : null}
			</div>
		),
		[file, overMedia]
	);

	const closeButton = useMemo(
		() => (
			<button
				onClick={onClose}
				className={`rounded-md p-1.5 transition-colors ${chromeIdle} ${chromeHover}`}
			>
				<X size={16} weight="bold" />
			</button>
		),
		[onClose, overMedia]
	);

	const infoButton = useMemo(
		() => (
			<button
				onClick={() => setShowMetadata((s) => !s)}
				className={`rounded-md p-1.5 transition-colors ${chromeHover} ${showMetadata ? chromeActive : chromeIdle}`}
title={t("inspector.preview.details")}
			>
				<Info size={16} weight="bold" />
			</button>
		),
		[showMetadata, overMedia]
	);

	const slideshowButton = useMemo(
		() => (
			<button
				onClick={() => setIsSlideshow((s) => !s)}
				className={`rounded-md p-1.5 transition-colors ${chromeHover} ${isSlideshow ? chromeActive : chromeIdle}`}
title={isSlideshow ? t("inspector.preview.stopSlideshow") : t("inspector.preview.startSlideshow")}
			>
				{isSlideshow ? (
					<Pause size={16} weight="bold" />
				) : (
					<Play size={16} weight="fill" />
				)}
			</button>
		),
		[isSlideshow, overMedia]
	);

	if (!portalTarget) return null;

	const content = (
		<AnimatePresence mode="wait">
			{isOpen && (
				<motion.div
					key="fullscreen-preview"
					initial={{ opacity: 0 }}
					animate={{ opacity: 1 }}
					exit={{ opacity: 0 }}
					transition={{ duration: 0.2 }}
					data-quick-preview
					onPointerDown={(event) => {
						if (event.target === event.currentTarget) onClose();
					}}
					className={`absolute inset-0 flex flex-col ${getBackgroundClass()}`}
				>
					{!file && isLoading ? (
						<div className="flex h-full items-center justify-center text-ink">
<div className="animate-pulse">{t("inspector.loading")}</div>
						</div>
					) : !file && error ? (
						<div className="flex h-full items-center justify-center text-status-error">
							<div>
								<div className="mb-2 text-lg font-medium">
									{t("ui.errorLoadingFile")}
								</div>
								<div className="text-sm">{error.message}</div>
							</div>
						</div>
					) : !file ? (
						<div className="flex h-full items-center justify-center text-ink-dull">
<div>{t("inspector.preview.fileNotFound")}</div>
						</div>
					) : (
						<>
							{/* TopBar content via portal */}
							<TopBarPortal
								left={
									<>
										{(hasPrevious || hasNext) && (
											<TopBarItem
												id="preview-navigation"
label={t("inspector.preview.navigation")}
												priority="high"
											>
												{navigationButtons}
											</TopBarItem>
										)}
									</>
								}
								center={
									<TopBarItem
										id="preview-filename"
label={t("inspector.preview.fileName")}
										priority="high"
									>
										{filenameDisplay}
									</TopBarItem>
								}
								right={
									<>
										{hasNext && (
											<TopBarItem
												id="preview-slideshow"
label={t("inspector.preview.slideshow")}
												priority="high"
											>
												{slideshowButton}
											</TopBarItem>
										)}
										<TopBarItem
											id="preview-details"
label={t("inspector.preview.details")}
											priority="high"
										>
											{infoButton}
										</TopBarItem>
										<TopBarItem
											id="preview-close"
label={t("inspector.preview.close")}
											priority="high"
											onClick={onClose}
										>
											{closeButton}
										</TopBarItem>
									</>
								}
							/>

							{/* Content Area - padded to fit between sidebar/inspector, expands on zoom */}
							<div
								className={`flex-1 pt-14 pb-10 ${isZoomed ? "overflow-visible" : "overflow-hidden"}`}
								style={{
									paddingLeft: isZoomed ? 0 : sidebarWidth,
									paddingRight: isZoomed
										? 0
										: inspectorWidth +
											(showMetadata ? METADATA_PANEL_WIDTH : 0),
									transition: "padding 0.3s ease-out",
								}}
							>
								<ContentRenderer
									file={file}
									overMedia={overMedia}
									onZoomChange={setIsZoomed}
									onVideoControlsStateChange={
										setVideoControlsState
									}
									onShowVideoControlsChange={
										setShowVideoControls
									}
									getVideoCallbacks={setVideoCallbacks}
								/>
							</div>

							{/* Video Controls Overlay - fixed position, always uses sidebar/inspector padding */}
							{videoControlsState &&
								videoCallbacks &&
								getContentKind(file) === "video" && (
									<div
										className="absolute inset-0"
										style={{
											paddingTop: "56px", // TopBar height
											paddingBottom: "40px", // Footer height
											pointerEvents: "none", // Let clicks through except on controls themselves
										}}
									>
										<VideoControls
											file={file}
											state={videoControlsState}
											callbacks={videoCallbacks}
											showControls={showVideoControls}
											sidebarWidth={sidebarWidth}
											inspectorWidth={inspectorWidth}
										/>
									</div>
								)}

							{/* Footer with keyboard hints */}
							<div className="absolute bottom-0 left-0 right-0 z-10 px-6 py-3">
								<div className={`text-center text-xs ${overMedia ? "text-white/50" : "text-ink-dull"}`}>
									<span className={hintKey}>ESC</span>{" "}
									{t("inspector.preview.hintOr")}{" "}
									<span className={hintKey}>Space</span>{" "}
									{t("inspector.preview.hintClose")}
									{(hasPrevious || hasNext) && (
										<>
											{" · "}
											<span className={hintKey}>
												←
											</span>{" "}
											/{" "}
											<span className={hintKey}>
												→
											</span>{" "}
											{t("inspector.preview.hintNavigate")}
										</>
									)}
								</div>
							</div>

							{/* Metadata panel, offset so the inspector (which sits above
							    this layer) never covers it */}
							<AnimatePresence>
								{showMetadata && file && (
									<MetadataPanel
										key={file.id}
										file={file}
										offsetRight={inspectorWidth}
										onClose={() => setShowMetadata(false)}
									/>
								)}
							</AnimatePresence>
						</>
					)}
				</motion.div>
			)}
		</AnimatePresence>
	);

	return createPortal(content, portalTarget);
}

export { PREVIEW_LAYER_ID };
