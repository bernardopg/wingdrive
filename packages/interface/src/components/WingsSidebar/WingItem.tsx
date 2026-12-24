import { memo } from "react";
import { useTranslation } from "../../i18n";
import { DotsSixVertical } from "@phosphor-icons/react";
import {useSidebarNavigate} from "../TabManager/useSidebarNavigate";
import clsx from "clsx";
import type { Location, WingItem as WingItemType } from "@wingdrive/ts-client";
import { Thumb } from "../../routes/explorer/File/Thumb";
import { useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";

import {
	resolveItemMetadata,
	isRawLocation,
	type IconData,
} from "./hooks/wingItemUtils";
import { useWingItemActive } from "./hooks/useWingItemActive";
import { useWingItemDropZones } from "./hooks/useWingItemDropZones";
import { useWingItemContextMenu } from "./hooks/useWingItemContextMenu";
import { useExplorer, getWingItemKeyFromRoute } from "../../routes/explorer/context";
import { useOpenInNewTabAction } from "../../routes/explorer/OpenFileProvider";
import { ThemedIcon } from "../ThemedIcon";

// Overrides for customizing item appearance and behavior
export interface WingItemOverrides {
	label?: string;
	icon?: string;
	onClick?: (e?: React.MouseEvent) => void;
	onContextMenu?: (e: React.MouseEvent) => void;
}

export interface WingItemProps {
	item: WingItemType | Location;
	wingId?: string;
	groupId?: string | null;
	// Behavior flags
	sortable?: boolean;
	allowInsertion?: boolean;
	isLastItem?: boolean;
	// Overrides
	overrides?: WingItemOverrides;
	rightComponent?: React.ReactNode;
	/** Rendered outside the main button, for actions like reconnect. */
	rightAction?: React.ReactNode;
	// Legacy props (for backwards compatibility during migration)
	volumeData?: { device_slug: string; mount_path: string };
	customIcon?: string;
	customLabel?: string;
	onClick?: (e?: React.MouseEvent) => void;
	onContextMenu?: (e: React.MouseEvent) => void;
	className?: string;
	/** Route a middle-click or Ctrl+click opens in a new tab, for items with a custom onClick. */
	tabRoute?: string;
}

// Icon component that handles both component icons and image icons
function ItemIcon({ icon, active }: { icon: IconData; active: boolean }) {
	if (icon.type === "image") {
		return <ThemedIcon src={icon.icon} alt="" className="size-4 shrink-0" />;
	}
	const IconComponent = icon.icon;
	return (
		<span className="shrink-0">
			<IconComponent
				size={16}
				weight="bold"
				className={active ? "text-symbol-active" : "text-sidebar-symbol"}
			/>
		</span>
	);
}

// Insertion line indicator
function InsertionLine({ visible }: { visible: boolean }) {
	if (!visible) return null;
	return (
		<div className="absolute -top-[1px] left-2 right-2 h-[2px] bg-accent z-20 rounded-full" />
	);
}

// Bottom insertion line (for last items)
function BottomInsertionLine({ visible }: { visible: boolean }) {
	if (!visible) return null;
	return (
		<div className="absolute -bottom-[1px] left-2 right-2 h-[2px] bg-accent z-20 rounded-full" />
	);
}

// Drop highlight ring for drop-into targets
function DropHighlight({ visible }: { visible: boolean }) {
	if (!visible) return null;
	return (
		<div className="absolute inset-0 rounded-md ring-2 ring-accent/50 ring-inset pointer-events-none z-10" />
	);
}

// Drop zone overlays (invisible hit areas)
interface DropZoneOverlaysProps {
	isDropTarget: boolean;
	setTopRef: (node: HTMLElement | null) => void;
	setBottomRef: (node: HTMLElement | null) => void;
	setMiddleRef: (node: HTMLElement | null) => void;
}

function DropZoneOverlays({
	isDropTarget,
	setTopRef,
	setBottomRef,
	setMiddleRef,
}: DropZoneOverlaysProps) {
	if (isDropTarget) {
		return (
			<>
				{/* Top zone - insertion above */}
				<div
					ref={setTopRef}
					className="absolute left-0 right-0 pointer-events-none"
					style={{
						top: "-2px",
						height: "calc(25% + 2px)",
						zIndex: 10,
					}}
				/>
				{/* Middle zone - drop into folder */}
				<div
					ref={setMiddleRef}
					className="absolute left-0 right-0 pointer-events-none"
					style={{ top: "25%", height: "50%", zIndex: 11 }}
				/>
				{/* Bottom zone - insertion below */}
				<div
					ref={setBottomRef}
					className="absolute left-0 right-0 pointer-events-none"
					style={{
						bottom: "-2px",
						height: "calc(25% + 2px)",
						zIndex: 10,
					}}
				/>
			</>
		);
	}

	return (
		<>
			{/* Top zone - insertion above */}
			<div
				ref={setTopRef}
				className="absolute left-0 right-0 pointer-events-none"
				style={{ top: "-2px", height: "calc(50% + 2px)", zIndex: 10 }}
			/>
			{/* Bottom zone - insertion below */}
			<div
				ref={setBottomRef}
				className="absolute left-0 right-0 pointer-events-none"
				style={{
					bottom: "-2px",
					height: "calc(50% + 2px)",
					zIndex: 10,
				}}
			/>
		</>
	);
}

/**
 * Reads the Explorer state the item needs (whether it is active) and leaves
 * the rest to a memoized body. The Explorer context changes several times per
 * folder change; the body used to re-render for each of them, for every item.
 */
export function WingItem(props: WingItemProps) {
	const { loadPreferencesForWingItem } = useExplorer();
	const { path } = resolveItemMetadata(props.item, {
		volumeData: props.volumeData,
		customIcon: props.overrides?.icon ?? props.customIcon,
		customLabel: props.overrides?.label ?? props.customLabel,
	});
	const isActive = useWingItemActive({
		item: props.item as WingItemType,
		path,
		hasCustomOnClick: !!(props.overrides?.onClick ?? props.onClick),
	});
	return (
		<WingItemBody
			{...props}
			isActive={isActive}
			loadPreferencesForWingItem={loadPreferencesForWingItem}
		/>
	);
}

interface WingItemBodyProps extends WingItemProps {
	isActive: boolean;
	loadPreferencesForWingItem: (id: string) => void;
}

const WingItemBody = memo(function WingItemBody({
	item,
	wingId,
	groupId,
	sortable = false,
	allowInsertion = true,
	isLastItem = false,
	overrides,
	rightComponent,
	rightAction,
	// Legacy props
	volumeData,
	customIcon,
	customLabel,
	onClick: legacyOnClick,
	onContextMenu: legacyOnContextMenu,
	className,
	isActive,
	loadPreferencesForWingItem,
	tabRoute,
}: WingItemBodyProps) {
	const {t} = useTranslation("navigation");
	const navigate = useSidebarNavigate();
	const openInNewTab = useOpenInNewTabAction();

	// Merge legacy props into overrides
	const effectiveOverrides: WingItemOverrides = {
		...overrides,
		label: overrides?.label ?? customLabel,
		icon: overrides?.icon ?? customIcon,
		onClick: overrides?.onClick ?? legacyOnClick,
		onContextMenu: overrides?.onContextMenu ?? legacyOnContextMenu,
	};

	// Resolve metadata (icon, label, path)
	const { icon, label, path } = resolveItemMetadata(item, {
		volumeData,
		customIcon: effectiveOverrides.icon,
		customLabel: effectiveOverrides.label,
	});

	// Get resolved file for thumbnail rendering
	const resolvedFile = isRawLocation(item)
		? undefined
		: (item as WingItemType).resolved_file;


	// Drop zone management
	const dropZones = useWingItemDropZones({
		item: item as WingItemType,
		allowInsertion,
		wingId,
		groupId,
		volumeData,
	});

	// Context menu
	const contextMenu = useWingItemContextMenu({
		item: item as WingItemType,
		path,
		wingId,
		loadPreferencesForWingItem,
	});

	// Sortable drag/drop
	const {
		attributes: sortableAttributes,
		listeners: sortableListeners,
		setNodeRef: setSortableRef,
		setActivatorNodeRef,
		transform,
		transition,
		isDragging: isSortableDragging,
	} = useSortable({
		id: (item as WingItemType).id,
		disabled: !sortable,
		data: { label },
	});

	const style = sortable
		? {
				transform: CSS.Transform.toString(transform),
				transition,
			}
		: undefined;

	// Event handlers
	const newTabRoute = tabRoute ?? path;
	const openInTab = (e: React.MouseEvent) => {
		if (!newTabRoute) return false;
		e.preventDefault();
		e.stopPropagation();
		openInNewTab(newTabRoute, label);
		return true;
	};

	const handleClick = (e: React.MouseEvent) => {
		// Ctrl+click opens a new tab, as in a browser.
		if ((e.ctrlKey || e.metaKey) && openInTab(e)) return;
		if (effectiveOverrides.onClick) {
			effectiveOverrides.onClick(e);
		} else if (path) {
			// Extract pathname and search from the path
			const [pathname, search] = path.includes("?")
				? [path.split("?")[0], "?" + path.split("?")[1]]
				: [path, ""];
			const wingItemKey = getWingItemKeyFromRoute(pathname, search);
			loadPreferencesForWingItem(wingItemKey);
			navigate(path);
		}
	};

	const handleContextMenu = async (e: React.MouseEvent) => {
		if (effectiveOverrides.onContextMenu) {
			effectiveOverrides.onContextMenu(e);
			return;
		}

		e.preventDefault();
		e.stopPropagation();
		await contextMenu.show(e);
	};

	// Computed visibility for indicators
	const showTopLine =
		dropZones.isOverTop &&
		!isSortableDragging &&
		!dropZones.isDraggingSortableItem;
	const showBottomLine =
		dropZones.isOverBottom &&
		isLastItem &&
		!dropZones.isDraggingSortableItem;
	const showDropHighlight =
		dropZones.isOverMiddle &&
		dropZones.isDropTarget &&
		!isSortableDragging &&
		!dropZones.isDraggingSortableItem;

	return (
		<div
			ref={setSortableRef}
			style={style}
			className={clsx(
				"relative",
				isSortableDragging && "opacity-50 z-50",
			)}
		>
			<InsertionLine visible={showTopLine} />
			<DropHighlight visible={showDropHighlight} />

			<div className="relative flex items-center">
				<DropZoneOverlays
					isDropTarget={dropZones.isDropTarget}
					setTopRef={dropZones.setTopRef}
					setBottomRef={dropZones.setBottomRef}
					setMiddleRef={dropZones.setMiddleRef}
				/>

				<button
					onClick={handleClick}
					onAuxClick={(e) => {
						if (e.button === 1) openInTab(e);
					}}
					onContextMenu={handleContextMenu}
					className={clsx(
						"relative flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium outline-none transition-colors focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent/70",
						isActive
							? "bg-sidebar-selected/30 text-sidebar-ink"
							: [className || "text-sidebar-ink-dull", "hover:text-sidebar-ink hover:bg-sidebar-selected/20"],
						showDropHighlight && "bg-accent/10",
					)}
				>
					{resolvedFile ? (
						<Thumb
							file={resolvedFile}
							size={16}
							className="shrink-0"
						/>
					) : (
						<ItemIcon icon={icon} active={isActive} />
					)}
					<span className="flex-1 truncate text-left">{label}</span>
					{rightComponent}
				</button>
				{rightAction}
				{sortable && (
					<button ref={setActivatorNodeRef} type="button" {...sortableAttributes} {...sortableListeners}
						aria-label={t("sidebar.reorderItem", {name: label})}
						className="group/icon cursor-grab rounded-md p-1 opacity-50 transition-opacity hover:opacity-100 focus-visible:opacity-100 focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent active:cursor-grabbing">
						<DotsSixVertical size={14} className="text-sidebar-symbol group-hover/icon:text-sidebar-ink" aria-hidden="true" />
					</button>
				)}
			</div>

			<BottomInsertionLine visible={showBottomLine} />
		</div>
	);
});
