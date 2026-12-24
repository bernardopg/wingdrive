import { Check, CircleHalf } from "@phosphor-icons/react";
import clsx from "clsx";
import { themePreviewClass, themeStyle } from "../../theme/apply";
import type { ThemeColors } from "../../theme/tokens";

/** A theme as a small window in its own colors. */
export function ThemeOption({
  id,
  colors = {},
  label,
  hint,
  adaptiveHint,
  selected,
  onSelect,
  disabled,
}: {
  id: string;
  /** The colors of a custom theme, over the built-in theme `id` */
  colors?: ThemeColors;
  label: string;
  hint?: string;
  adaptiveHint?: string;
  selected: boolean;
  onSelect: () => void;
  disabled: boolean;
}) {
  return (
    <button
      type="button"
      aria-pressed={selected}
      disabled={disabled}
      onClick={onSelect}
      title={adaptiveHint ? `${label} · ${adaptiveHint}` : label}
      className={clsx(
        "group w-full rounded-lg border disabled:opacity-60 p-1.5 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent",
        selected ? "border-accent bg-accent/10" : "border-app-line bg-app-box hover:border-ink-faint"
      )}
    >
      <div className={clsx("flex h-14 overflow-hidden rounded-md border border-app-line", themePreviewClass(id))} style={themeStyle(colors)}>
        <div className="w-1/4 space-y-1 border-r border-sidebar-line bg-sidebar p-1">
          <div className="h-1.5 rounded-sm bg-sidebar-selected" />
          <div className="h-1 w-3/4 rounded-sm bg-sidebar-symbol/70" />
          <div className="h-1 w-1/2 rounded-sm bg-sidebar-symbol/70" />
        </div>
        <div className="flex flex-1 flex-col gap-1 bg-app p-1.5">
          <div className="h-1 w-3/4 rounded-sm bg-ink-dull/60" />
          <div className="h-1 w-1/2 rounded-sm bg-ink-faint/40" />
          <div className="mt-auto h-2 w-1/3 rounded-sm bg-accent" />
        </div>
      </div>
      <div className="mt-1.5 flex items-center gap-1 px-0.5">
        <span className="min-w-0 flex-1 truncate text-xs font-medium text-ink">{label}</span>
        {hint && <span className="shrink-0 rounded bg-app-hover px-1 text-tiny text-ink-dull">{hint}</span>}
        {adaptiveHint && <CircleHalf className="size-3 shrink-0 text-ink-faint" aria-label={adaptiveHint} />}
        {selected && <Check className="size-3 shrink-0 text-link" weight="bold" />}
      </div>
    </button>
  );
}
