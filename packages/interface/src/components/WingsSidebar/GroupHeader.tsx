import { CaretRight, DotsSixVertical, PencilSimple, Trash } from "@phosphor-icons/react";
import clsx from "clsx";
import { useState } from "react";
import { useTranslation } from "../../i18n";
import { useContextMenu } from "../../hooks/useContextMenu";
import { useLibraryMutation } from "@wingdrive/ts-client";
import type { WingGroup } from "@wingdrive/ts-client";

interface GroupHeaderProps {
  label: string;
  isCollapsed: boolean;
  onToggle: () => void;
  rightComponent?: React.ReactNode;
  /** Buttons beside the header, outside its toggle button. */
  actions?: React.ReactNode;
  sortableAttributes?: any;
  sortableListeners?: any;
  group?: WingGroup;
  allowCustomization?: boolean;
}

export function GroupHeader({
  label,
  isCollapsed,
  onToggle,
  rightComponent,
  actions,
  sortableAttributes,
  sortableListeners,
  group,
  allowCustomization = false,
}: GroupHeaderProps) {
const { t } = useTranslation("navigation");
  const hasSortable = sortableAttributes && sortableListeners;
  const [isRenaming, setIsRenaming] = useState(false);
  const [newName, setNewName] = useState(label);
  
  const updateGroup = useLibraryMutation("wings.update_group");
  const deleteGroup = useLibraryMutation("wings.delete_group");

  const handleRename = async () => {
    if (!group || !newName.trim() || newName === label) {
      setIsRenaming(false);
      setNewName(label);
      return;
    }

    try {
      await updateGroup.mutateAsync({
        group_id: group.id,
        name: newName.trim(),
        is_collapsed: null,
      });
      setIsRenaming(false);
    } catch (error) {
      console.error("Failed to rename group:", error);
      setNewName(label);
      setIsRenaming(false);
    }
  };

  const handleDelete = async () => {
    if (!group) return;
    
    try {
      await deleteGroup.mutateAsync({ group_id: group.id });
    } catch (error) {
      console.error("Failed to delete group:", error);
    }
  };

  const contextMenu = useContextMenu({
    items: [
      {
        icon: PencilSimple,
        label: t("groups.rename"),
        onClick: () => {
          setNewName(label);
          setIsRenaming(true);
        },
        condition: () => allowCustomization,
      },
      { type: "separator" },
      {
        icon: Trash,
        label: t("groups.delete"),
        onClick: handleDelete,
        variant: "danger" as const,
        condition: () => allowCustomization,
      },
    ],
  });

  const handleContextMenu = async (e: React.MouseEvent) => {
    if (!allowCustomization) return;
    e.preventDefault();
    e.stopPropagation();
    await contextMenu.show(e);
  };

  return (
    <div className="mb-1 flex w-full items-center gap-1 px-1">
      {/* Drag Handle - Only show if sortable */}
      {hasSortable && (
        <div
          {...sortableAttributes}
          {...sortableListeners}
          aria-label={t("sidebar.reorderItem", {name: label})}
          className="group/icon cursor-grab active:cursor-grabbing py-2 px-0.5 -ml-1"
        >
          <DotsSixVertical size={12} weight="bold" className="text-sidebar-symbol group-hover/icon:text-sidebar-ink transition-colors" />
        </div>
      )}

      {/* Collapsible Button or Rename Input */}
      {isRenaming ? (
        <input
          type="text"
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              handleRename();
            } else if (e.key === "Escape") {
              setIsRenaming(false);
              setNewName(label);
            }
          }}
          onBlur={handleRename}
          autoFocus
          className="flex-1 px-2 py-1 text-tiny font-semibold tracking-wider rounded-md bg-sidebar-box border border-sidebar-line text-sidebar-ink placeholder:text-sidebar-ink-faint outline-none focus:border-accent"
        />
      ) : (
        <button
          onClick={onToggle}
          onContextMenu={handleContextMenu}
          className="flex-1 flex items-center gap-2 py-2 text-tiny font-semibold tracking-wider text-sidebar-ink-faint hover:text-sidebar-ink transition-colors min-h-[32px]"
        >
          <CaretRight
            className={clsx("text-sidebar-symbol transition-transform", !isCollapsed && "rotate-90")}
            size={10}
            weight="bold"
          />
          <span>{label}</span>
          {rightComponent}
        </button>
      )}
      {actions}
    </div>
  );
}
