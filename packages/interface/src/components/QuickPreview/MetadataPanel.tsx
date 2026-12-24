import { motion } from "framer-motion";
import { Camera, HardDrive, Plus, Star, Tag, X } from "@phosphor-icons/react";
import { useCallback, useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { File } from "@wingdrive/ts-client";
import { fileDisplaySize, getContentKind } from "@wingdrive/ts-client";
import { TagPill, TagSelectorButton } from "../Tags";
import { formatBytes } from "../../routes/explorer/utils";
import {
	useLibraryMutation,
} from "../../contexts/WingDriveContext";
import { useRefetchTagQueries } from "../../hooks/useRefetchTagQueries";
import { toast } from "@wingdrive/primitives";
import { useTranslation } from "../../i18n";
import {uiLocale} from "../../i18n";

interface MetadataPanelProps {
	file: File;
	onClose: () => void;
	/** Width of the inspector, which renders above the preview layer. */
	offsetRight?: number;
}

/**
 * Slide-in metadata panel for the fullscreen preview.
 *
 * Shows dimensions, media data (camera, duration, codecs), timestamps and
 * tags in a dark glass panel so details never distract from the preview.
 */
export function MetadataPanel({
	file,
	onClose,
	offsetRight = 0,
}: MetadataPanelProps) {
const { t } = useTranslation("inspector");
	const displaySize = fileDisplaySize(file);
	const refetchTagQueries = useRefetchTagQueries();
	const applyTag = useLibraryMutation("tags.apply", {
		onSuccess: refetchTagQueries,
	});
	const unapplyTags = useLibraryMutation("tags.unapply", {
		onSuccess: refetchTagQueries,
	});
	const queryClient = useQueryClient();
	// The star is rendered from listing queries elsewhere (explorer, favorites),
	// so a local toggle alone would leave those views stale.
	const refetchFileQueries = useCallback(() => {
		for (const key of [
			"query:files.directory_listing",
			"query:files.media_listing",
			"query:files.by_id",
		]) {
			queryClient.refetchQueries({
				queryKey: [key],
				exact: false,
				type: "all",
			});
		}
	}, [queryClient]);
	const setFavorite = useLibraryMutation("metadata.set_favorite", {
		onSuccess: refetchFileQueries,
	});
	// Optimistic local flag; resync whenever the file is refetched or swapped.
	const [isFavorite, setIsFavorite] = useState(file.favorite);
	useEffect(() => {
		setIsFavorite(file.favorite);
	}, [file.id, file.favorite]);

	const kind = getContentKind(file);
	const isImage = kind === "image" && file.image_media_data;
	const isVideo = kind === "video" && file.video_media_data;
	const isAudio = kind === "audio" && file.audio_media_data;

	const dimensionLine = isImage
		? `${file.image_media_data!.width} × ${file.image_media_data!.height}`
		: isVideo
			? `${file.video_media_data!.width} × ${file.video_media_data!.height}`
			: null;

	const duration =
		isVideo && file.video_media_data!.duration_seconds != null
			? formatDuration(file.video_media_data!.duration_seconds)
			: isAudio && file.audio_media_data!.duration_seconds != null
				? formatDuration(file.audio_media_data!.duration_seconds)
				: null;

	const camera = isImage
		? file.image_media_data!.camera_make || file.image_media_data!.camera_model
		: null;
	const exposure = isImage
		? [
				file.image_media_data!.focal_length &&
					`${file.image_media_data!.focal_length}mm`,
				file.image_media_data!.aperture &&
					`ƒ/${file.image_media_data!.aperture}`,
				file.image_media_data!.shutter_speed &&
					`${file.image_media_data!.shutter_speed}s`,
				file.image_media_data!.iso &&
					`ISO ${file.image_media_data!.iso}`,
			].filter(Boolean)
		: [];

	const videoCodec = isVideo ? file.video_media_data!.codec : null;
	const audioCodec = isAudio ? file.audio_media_data!.codec : null;

	const physicalPath =
		"Physical" in file.wing_path ? file.wing_path.Physical.path : null;

	return (
		<motion.aside
			initial={{ x: 40, opacity: 0 }}
			animate={{ x: 0, opacity: 1 }}
			exit={{ x: 40, opacity: 0 }}
			transition={{ duration: 0.18, ease: "easeOut" }}
			style={{ right: offsetRight }}
			className="absolute top-0 z-20 flex h-full w-[300px] flex-col border-l border-app-line bg-app/95 backdrop-blur-2xl"
		>
			{/* Header */}
			<div className="flex items-center justify-between border-b border-app-line px-4 py-3">
				<div className="text-sm font-medium text-ink">
					{t("ui.details")}
				</div>
				<div className="flex items-center gap-1">
					<button
						onClick={async () => {
							const next = !isFavorite;
							setIsFavorite(next);
							try {
								await setFavorite.mutateAsync({
									entry_uuid: file.id,
									is_favorite: next,
								});
							} catch (err) {
								setIsFavorite(!next);
								toast.error(t("favoriteFailed", { error: String(err) }));
							}
						}}
						className={`rounded-md p-1.5 transition-colors hover:bg-app-hover ${
							isFavorite
								? "text-status-warning"
								: "text-symbol hover:text-ink"
						}`}
						title={isFavorite ? t("inspector.preview.removeFavorite") : t("inspector.preview.addFavorite")}
					>
						<Star
							size={14}
							weight={isFavorite ? "fill" : "regular"}
						/>
					</button>
					<button
						onClick={onClose}
						className="rounded-md p-1.5 text-symbol transition-colors hover:bg-app-hover hover:text-ink"
					>
						<X size={14} weight="bold" />
					</button>
				</div>
			</div>

			{/* Scrollable content */}
			<div className="flex-1 space-y-5 overflow-y-auto px-4 py-4 text-sm">
				{/* Tags */}
				<section className="space-y-2">
					<SectionLabel icon={<Tag size={13} weight="fill" className="text-symbol" />}>
						{t("ui.tags")}
					</SectionLabel>
					<div className="flex flex-wrap items-center gap-1.5">
						{file.tags && file.tags.length > 0
							? file.tags.map((tag) => (
									<TagPill
										key={tag.id}
										color={tag.color || "#3B82F6"}
										size="xs"
										onRemove={async () => {
											try {
												await unapplyTags.mutateAsync({
													entry_ids: [file.id],
													tag_ids: [tag.id],
												});
											} catch (err) {
												toast.error(
													`Failed to remove tag: ${err}`,
												);
											}
										}}
									>
										{tag.canonical_name}
									</TagPill>
								))
							: null}
						<TagSelectorButton
							onSelect={async (tag) => {
								try {
									await applyTag.mutateAsync({
										targets: file.content_identity?.uuid
											? {
													type: "Content",
													ids: [
														file.content_identity.uuid,
													],
												}
											: {
													type: "EntryUuid",
													ids: [file.id],
												},
										tag_ids: [tag.id],
										source: "User",
										confidence: 1.0,
										applied_context: null,
										instance_attributes: null,
									});
								} catch (err) {
									toast.error(
										`Failed to add tag: ${err}`,
									);
								}
							}}
							contextTags={file.tags || []}
							fileId={file.id}
							contentId={file.content_identity?.uuid}
							trigger={
								<button className="flex items-center gap-1 rounded-full border border-app-line bg-app-box px-2 py-0.5 text-[11px] font-medium text-ink-dull transition-colors hover:bg-app-hover hover:text-ink">
									<Plus size={10} weight="bold" className="text-symbol" />
									{t("ui.addTags")}
								</button>
							}
						/>
					</div>
				</section>

				{/* Media specifics */}
				{(dimensionLine || duration || videoCodec || audioCodec) && (
					<section className="space-y-2">
						<SectionLabel
							icon={<Camera size={13} weight="fill" className="text-symbol" />}
						>
							{t("ui.media")}
						</SectionLabel>
						<dl className="space-y-1.5">
							{dimensionLine && (
								<Row label={t("inspector.file.dimensions")}>
									{dimensionLine}
								</Row>
							)}
							{duration && <Row label={t("inspector.file.duration")}>{duration}</Row>}
							{videoCodec && (
								<Row label={t("inspector.file.codec")}>{videoCodec}</Row>
							)}
							{audioCodec && (
								<Row label={t("inspector.file.codec")}>{audioCodec}</Row>
							)}
						</dl>
						{camera && (
							<div className="mt-2 flex items-center gap-2 text-ink-dull">
								<span className="text-xs">{camera}</span>
							</div>
						)}
						{exposure.length > 0 && (
							<div className="flex flex-wrap gap-1.5">
								{exposure.map((part) => (
									<span
										key={part}
										className="rounded-md bg-app-box px-1.5 py-0.5 text-[11px] text-ink-dull"
									>
										{part}
									</span>
								))}
							</div>
						)}
					</section>
				)}

				{/* File facts */}
				<section className="space-y-2">
					<SectionLabel
						icon={<HardDrive size={13} weight="fill" className="text-symbol" />}
					>
						{t("ui.file")}
					</SectionLabel>
					<dl className="space-y-1.5">
						{displaySize !== null && (
							<Row label={t("inspector.file.size")}>
								{formatBytes(displaySize)}
							</Row>
						)}
						<Row label={t("inspector.file.created")}>
							{formatDate(file.created_at)}
						</Row>
						<Row label={t("inspector.file.modified")}>
							{formatDate(file.modified_at)}
						</Row>
						{file.content_identity?.content_hash && (
							<Row label={t("inspector.preview.contentHash")} mono>
								{shortHash(
									file.content_identity.content_hash,
								)}
							</Row>
						)}
					</dl>
				</section>

				{/* Location */}
				{physicalPath && (
					<section className="space-y-2">
						<SectionLabel
							icon={<HardDrive size={13} weight="fill" className="text-symbol" />}
						>
							{t("ui.location")}
						</SectionLabel>
						<div className="break-all rounded-md bg-app-box px-2.5 py-2 text-xs leading-relaxed text-ink-dull">
							{physicalPath}
						</div>
					</section>
				)}
			</div>
		</motion.aside>
	);
}

function SectionLabel({
	icon,
	children,
}: {
	icon: React.ReactNode;
	children: React.ReactNode;
}) {
	return (
		<div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-ink-faint">
			{icon}
			{children}
		</div>
	);
}

function Row({
	label,
	children,
	mono,
}: {
	label: string;
	children: React.ReactNode;
	mono?: boolean;
}) {
	return (
		<div className="flex items-baseline justify-between gap-3">
			<dt className="flex-shrink-0 text-xs text-ink-faint">{label}</dt>
			<dd
				className={`truncate text-right text-xs text-ink ${mono ? "font-mono" : ""}`}
			>
				{children}
			</dd>
		</div>
	);
}

function formatDuration(totalSeconds: number): string {
	const roundedSeconds = Math.round(totalSeconds);
	const minutes = Math.floor(roundedSeconds / 60);
	const seconds = roundedSeconds % 60;
	return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

function formatDate(date: string): string {
	return new Date(date).toLocaleDateString(uiLocale(), {
		year: "numeric",
		month: "short",
		day: "numeric",
	});
}

function shortHash(hash: string): string {
	return hash.length > 12 ? `${hash.slice(0, 6)}…${hash.slice(-6)}` : hash;
}
