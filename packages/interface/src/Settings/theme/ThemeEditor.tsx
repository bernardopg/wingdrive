import { ArrowUUpLeft, ArrowUUpRight, CheckCircle, Warning } from "@phosphor-icons/react";
import clsx from "clsx";
import { useCallback, useId, useMemo, useReducer, useState } from "react";
import { useTranslation } from "../../i18n";
import { fixContrast, measureContrast } from "../../theme/contrast";
import { deriveTheme, isDarkColor, MAIN_COLORS } from "../../theme/derive";
import { MAX_NAME, type ThemeDraft } from "../../theme/themeFile";
import { TOKEN_GROUPS, type ThemeColors, type ThemeToken } from "../../theme/tokens";
import { buttonClass, inputClass } from "../components";
import { ColorField } from "./ColorField";
import { ThemePreview } from "./ThemePreview";

interface History {
  steps: ThemeColors[];
  at: number;
  /** The color that the last step changed. Dragging in the picker makes one step, not hundreds. */
  last: ThemeToken | null;
}

type Edit = { colors: ThemeColors; token: ThemeToken | null } | { move: -1 | 1 };

function reduce({ steps, at, last }: History, edit: Edit): History {
  if ("move" in edit) {
    return { steps, at: Math.min(steps.length - 1, Math.max(0, at + edit.move)), last: null };
  }
  const merges = edit.token !== null && edit.token === last;
  const kept = steps.slice(0, merges ? at : at + 1);
  return { steps: [...kept, edit.colors], at: kept.length, last: edit.token };
}

const isMain = (token: ThemeToken): token is (typeof MAIN_COLORS)[number] =>
  (MAIN_COLORS as readonly ThemeToken[]).includes(token);

/** Edits a copy of the colors. The window keeps its theme until the person saves. */
export function ThemeEditor({
  draft,
  isSaving,
  onSave,
  onCancel,
}: {
  /** With a value for every color */
  draft: ThemeDraft;
  isSaving: boolean;
  onSave: (theme: ThemeDraft) => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation("settings", { keyPrefix: "appearance" });
  const nameId = useId();
  const [name, setName] = useState(draft.name);
  const [showAll, setShowAll] = useState(false);
  const [active, setActive] = useState<ThemeToken | null>(null);
  const [history, dispatch] = useReducer(reduce, { steps: [draft.colors], at: 0, last: null });
  const colors = history.steps[history.at];
  const base = isDarkColor(colors.app ?? "#000000") ? "dark" : "light";
  const problems = useMemo(() => measureContrast(colors).filter((result) => !result.passes), [colors]);

  const change = (token: ThemeToken, value: string) =>
    dispatch({ token, colors: !showAll && isMain(token) ? deriveTheme(colors, token, value) : { ...colors, [token]: value } });
  const fix = (tokens: Iterable<ThemeToken>) => {
    const next = { ...colors };
    for (const token of tokens) next[token] = fixContrast(next, token) ?? next[token];
    dispatch({ token: null, colors: next });
  };
  const pick = useCallback((token: ThemeToken) => {
    setActive(token);
    if (!isMain(token)) setShowAll(true);
    // The list may have to draw the field first
    requestAnimationFrame(() =>
      document.querySelector(`[data-token="${token}"]`)?.scrollIntoView({ block: "nearest", behavior: "smooth" })
    );
  }, []);

  const field = (token: ThemeToken) => (
    <ColorField
      key={token}
      token={token}
      value={colors[token] ?? "#000000"}
      original={draft.colors[token] ?? "#000000"}
      problems={problems.filter((result) => result.color === token)}
      active={active === token}
      onFocus={() => setActive(token)}
      onChange={(value) => change(token, value)}
      onFix={() => fix([token])}
    />
  );
  const historyButton = "rounded-md p-1.5 text-symbol hover:bg-app-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-30";

  return (
    <form
      className="@container space-y-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (name.trim()) onSave({ name: name.trim(), base, colors });
      }}
    >
      <div className="flex flex-wrap items-end gap-2">
        <div className="min-w-40 flex-1">
          <label htmlFor={nameId} className="mb-1 block text-xs font-medium text-ink-dull">
            {t("editor.name")}
          </label>
          <input id={nameId} value={name} maxLength={MAX_NAME} required onChange={(event) => setName(event.target.value)} className={inputClass} />
        </div>
        <button type="button" className={historyButton} disabled={history.at === 0} onClick={() => dispatch({ move: -1 })} aria-label={t("editor.undo")} title={t("editor.undo")}>
          <ArrowUUpLeft className="size-4" />
        </button>
        <button type="button" className={historyButton} disabled={history.at === history.steps.length - 1} onClick={() => dispatch({ move: 1 })} aria-label={t("editor.redo")} title={t("editor.redo")}>
          <ArrowUUpRight className="size-4" />
        </button>
        <button type="button" onClick={onCancel} className={clsx(buttonClass, "border border-app-line bg-app-button text-ink hover:bg-app-hover")}>
          {t("editor.cancel")}
        </button>
        <button type="submit" disabled={isSaving || !name.trim()} className={clsx(buttonClass, "bg-accent text-accent-ink hover:brightness-110")}>
          {t("editor.save")}
        </button>
      </div>

      <div role="status" className={clsx("flex items-center gap-2 text-sm", problems.length ? "text-status-warning" : "text-status-success")}>
        {problems.length ? <Warning weight="fill" className="size-4 shrink-0" /> : <CheckCircle weight="fill" className="size-4 shrink-0" />}
        <span className="flex-1">{problems.length ? t("editor.unreadable", { count: problems.length }) : t("editor.readable")}</span>
        {problems.length > 0 && (
          <button type="button" onClick={() => fix(new Set(problems.map((result) => result.color)))} className="font-medium text-link hover:underline">
            {t("editor.fixAll")}
          </button>
        )}
      </div>

      <div className="grid gap-4 @3xl:grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)]">
        <div className="order-2 min-w-0 space-y-3 @3xl:order-1">
          <div role="group" aria-label={t("editor.detail")} className="flex rounded-md border border-app-line bg-app-box p-0.5 text-sm">
            {[false, true].map((all) => (
              <button
                key={String(all)}
                type="button"
                aria-pressed={showAll === all}
                onClick={() => setShowAll(all)}
                className={clsx(
                  "flex-1 rounded px-3 py-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent",
                  showAll === all ? "bg-app-selected font-medium text-ink" : "text-ink-dull hover:text-ink"
                )}
              >
                {t(all ? "editor.all" : "editor.main")}
              </button>
            ))}
          </div>
          <p className="px-1 text-xs text-ink-dull">{t(showAll ? "editor.allHint" : "editor.mainHint")}</p>
          {showAll
            ? TOKEN_GROUPS.map((group) => (
                <fieldset key={group.id} className="rounded-lg border border-app-line bg-app-box p-1.5">
                  <legend className="px-1 text-xs font-semibold text-ink-dull">{t(`tokenGroups.${group.id}`)}</legend>
                  {group.tokens.map(field)}
                </fieldset>
              ))
            : <div className="rounded-lg border border-app-line bg-app-box p-1.5">{MAIN_COLORS.map(field)}</div>}
        </div>
        <div className="order-1 min-w-0 @3xl:order-2">
          <div className="@3xl:sticky @3xl:top-0">
            <ThemePreview colors={colors} base={base} active={active} onPick={pick} />
            <p className="mt-2 text-xs text-ink-dull">{t("editor.previewHint")}</p>
          </div>
        </div>
      </div>
    </form>
  );
}

