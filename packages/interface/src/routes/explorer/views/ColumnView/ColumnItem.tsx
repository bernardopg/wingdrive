import { memo, useCallback } from "react";
import clsx from "clsx";
import { useDroppable } from "@dnd-kit/core";
import type { File } from "@wingdrive/ts-client";
import { File as FileComponent } from "../../File";
import { useIsCut } from "../../../../hooks/useClipboard";
import { useDraggableFile } from "../../hooks/useDraggableFile";
import { useMiddleClickOpensTab } from "../../OpenFileProvider";

interface ColumnItemProps {
	file: File;
	selected: boolean;
	focused: boolean;
	onClick: (multi: boolean, range: boolean) => void;
	onDoubleClick?: () => void;
	onContextMenu?: (e: React.MouseEvent) => void;
}

export const ColumnItem = memo(
	function ColumnItem({
		file,
		selected,
		focused,
		onClick,
		onDoubleClick,
		onContextMenu,
	}: ColumnItemProps) {
		const handleClick = useCallback(
			(e: React.MouseEvent) => {
				const multi = e.metaKey || e.ctrlKey;
				const range = e.shiftKey;
				onClick(multi, range);
			},
			[onClick],
		);

		const handleAuxClick = useMiddleClickOpensTab(file);
		const isCut = useIsCut(file.wing_path);

		const handleDoubleClick = useCallback(() => {
			if (onDoubleClick) {
				onDoubleClick();
			}
		}, [onDoubleClick]);

		const { attributes, listeners, setNodeRef, isDragging } = useDraggableFile({
			file,
		});

		// Folders accept drops so dragging into a subfolder works in column view
		// too, not just in the grid (parity with FileCard's move-into target).
		const isFolder = file.kind === "Directory";
		const {
			setNodeRef: setDropNodeRef,
			isOver: isDropOver,
		} = useDroppable({
			id: `folder-drop-${file.id}`,
			disabled: !isFolder,
			data: {
				action: "move-into",
				targetType: "folder",
				targetId: file.id,
				targetPath: file.wing_path,
			},
		});

		const setCombinedNodeRef = useCallback(
			(node: HTMLElement | null) => {
				setNodeRef(node);
				if (isFolder) setDropNodeRef(node);
			},
			[setNodeRef, setDropNodeRef, isFolder],
		);

		return (
			<div ref={setCombinedNodeRef} {...listeners} {...attributes} tabIndex={-1} className="outline-none focus:outline-none">
				{isFolder && isDropOver && (
					<div className="absolute inset-0 rounded-md ring-2 ring-accent ring-inset pointer-events-none z-10" />
				)}
				<FileComponent
					file={file}
					selected={selected && !isDragging}
					onClick={handleClick}
					onDoubleClick={handleDoubleClick}
					onAuxClick={handleAuxClick}
					onContextMenu={onContextMenu}
					layout="row"
					data-file-id={file.id}
					className={clsx(
						"relative flex items-center gap-2 px-3 py-1.5 mx-2 rounded-md cursor-default transition-none",
						selected && !isDragging
							? // Not on the accent: folders are drawn in it
								"bg-app-selected text-ink ring-1 ring-inset ring-accent"
							: "text-ink",
						focused && !selected && "ring-2 ring-accent/50",
						isDragging && "opacity-40",
						isCut && !isDragging && "opacity-50",
						isFolder && isDropOver && "bg-accent/10",
					)}
				>
					<div className="[&_*]:!rounded-[3px] flex-shrink-0">
						<FileComponent.Thumb file={file} size={20} />
					</div>
					<span className="text-sm truncate flex-1">{file.name}{file.extension && `.${file.extension}`}</span>
					{file.kind === "Directory" && (
						<svg
							className={clsx("size-3", selected && !isDragging ? "text-symbol-active" : "text-symbol")}
							fill="none"
							viewBox="0 0 24 24"
							stroke="currentColor"
						>
							<path
								strokeLinecap="round"
								strokeLinejoin="round"
								strokeWidth={2}
								d="M9 5l7 7-7 7"
							/>
						</svg>
					)}
				</FileComponent>
			</div>
		);
	},
);