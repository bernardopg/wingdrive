import { ArrowCounterClockwise, Warning } from "@phosphor-icons/react";
import clsx from "clsx";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "../../i18n";
import { parseColor, toHex } from "../../theme/color";
import type { ContrastResult } from "../../theme/contrast";
import { isIconToken, ORIGINAL_ART, type ThemeToken } from "../../theme/tokens";

/** One color: a picker, its value as text, what it cannot be read on, and a way back. */
export function ColorField({
  token,
  value,
  original,
  problems,
  active,
  onFocus,
  onChange,
  onFix,
}: {
  token: ThemeToken;
  value: string;
  /** The value when the editor opened */
  original: string;
  problems: readonly ContrastResult[];
  active: boolean;
  onFocus: () => void;
  onChange: (value: string) => void;
  onFix: () => void;
}) {
  const { t } = useTranslation("settings", { keyPrefix: "appearance" });
  const id = useId();
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  const label = t(`tokens.${token}`);
  const keepsArt = value === ORIGINAL_ART;
  const invalid = !keepsArt && !parseColor(text);
  const worst = problems.reduce<ContrastResult | null>((low, next) => (!low || next.ratio < low.ratio ? next : low), null);

  const commit = (next: string) => {
    setText(next);
    const rgb = parseColor(next);
    if (rgb) onChange(toHex(rgb));
  };

  return (
    <div
      data-token={token}
      onFocus={onFocus}
      className={clsx("rounded-md border px-2 py-1.5", active ? "border-accent bg-app-selected-item" : "border-transparent")}
    >
      <div className="flex items-center gap-2">
        <input
          type="color"
          aria-label={t("editor.pick", { color: label })}
          value={toHex(parseColor(value) ?? [128, 128, 128])}
          onChange={(event) => commit(event.target.value)}
          className="size-7 shrink-0 cursor-pointer rounded border border-app-line bg-transparent p-0.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
        />
        <label htmlFor={id} className="min-w-0 flex-1 text-sm text-ink">
          {label}
        </label>
        <input
          id={id}
          value={keepsArt ? t("editor.originalArt") : text}
          readOnly={keepsArt}
          aria-invalid={invalid}
          spellCheck={false}
          onChange={(event) => commit(event.target.value)}
          onBlur={() => setText(value)}
          className={clsx(
            "w-24 rounded-md border bg-app-input px-2 py-1 font-mono text-xs text-ink focus:outline-none focus:ring-2 focus:ring-accent",
            invalid ? "border-status-error" : "border-app-line"
          )}
        />
        <button
          type="button"
          disabled={value === original}
          aria-label={t("editor.reset", { color: label })}
          title={t("editor.reset", { color: label })}
          onClick={() => onChange(original)}
          className="rounded p-1 text-symbol hover:bg-app-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-30"
        >
          <ArrowCounterClockwise className="size-3.5" />
        </button>
      </div>
      {isIconToken(token) && (
        <label className="mt-1 flex items-center gap-2 pl-9 text-xs text-ink-dull">
          <input
            type="checkbox"
            checked={keepsArt}
            onChange={(event) =>
              onChange(event.target.checked ? ORIGINAL_ART : original === ORIGINAL_ART ? "#8b5cf6" : original)
            }
            className="accent-accent"
          />
          {t("editor.keepArt")}
        </label>
      )}
      {worst && (
        <div className="mt-1 flex items-center gap-1.5 pl-9 text-xs text-status-warning">
          <Warning className="size-3.5 shrink-0" weight="fill" />
          <span className="min-w-0 flex-1">
            {t("editor.lowContrast", {
              ratio: worst.ratio.toFixed(1),
              min: worst.min,
              background: t(`tokens.${worst.on}`),
            })}
          </span>
          <button type="button" onClick={onFix} className="shrink-0 font-medium text-link hover:underline">
            {t("editor.fix")}
          </button>
        </div>
      )}
    </div>
  );
}
