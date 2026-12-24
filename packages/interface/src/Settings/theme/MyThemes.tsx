import { Copy, DownloadSimple, PencilSimple, Plus, Trash, UploadSimple } from "@phosphor-icons/react";
import type { CustomTheme } from "@wingdrive/ts-client";
import clsx from "clsx";
import { useRef, useState, type ReactNode } from "react";
import { usePlatform } from "../../contexts/PlatformContext";
import { useTranslation } from "../../i18n";
import { customPreference } from "../../theme/apply";
import { readThemeFile, themeFileName, writeThemeFile, type ThemeDraft } from "../../theme/themeFile";
import type { ThemeColors } from "../../theme/tokens";
import { ThemeOption } from "./ThemeOption";

const actionClass =
  "flex items-center gap-1.5 rounded-md border border-app-line bg-app-button px-2.5 py-1.5 text-sm font-medium text-ink hover:bg-app-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50";

function IconAction({ label, onClick, disabled, children }: { label: string; onClick: () => void; disabled?: boolean; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className="rounded p-1 text-symbol hover:bg-app-hover hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-50"
    >
      {children}
    </button>
  );
}

/** The themes that the person made, and the ways to get another one. */
export function MyThemes({
  themes,
  active,
  disabled,
  onSelect,
  onCreate,
  onEdit,
  onImport,
  onDelete,
}: {
  themes: readonly CustomTheme[];
  active: string;
  disabled: boolean;
  onSelect: (preference: string) => void;
  /** Starts from the theme that the window uses now */
  onCreate: () => void;
  onEdit: (theme: CustomTheme, copy: boolean) => void;
  onImport: (theme: ThemeDraft) => void;
  onDelete: (theme: CustomTheme) => void;
}) {
  const { t } = useTranslation("settings", { keyPrefix: "appearance.custom" });
  const platform = usePlatform();
  const fileRef = useRef<HTMLInputElement>(null);
  const [notice, setNotice] = useState("");

  const importFile = async (file: File | undefined) => {
    if (!file) return;
    const result = readThemeFile(await file.text());
    if ("error" in result) {
      setNotice(t(`errors.${result.error}`));
      return;
    }
    setNotice("");
    onImport(result.theme);
  };

  const exportFile = async (theme: CustomTheme) => {
    const text = writeThemeFile({ name: theme.name, base: theme.base, colors: theme.colors as ThemeColors });
    const name = themeFileName(theme.name);
    try {
      if (platform.saveTextFile) {
        if (await platform.saveTextFile(name, text, t("export"))) setNotice(t("exported", { name: theme.name }));
        return;
      }
      const url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = name;
      link.click();
      URL.revokeObjectURL(url);
      setNotice(t("exported", { name: theme.name }));
    } catch {
      setNotice(t("errors.save"));
    }
  };

  return (
    <section className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="flex-1 px-1 text-xs font-semibold uppercase tracking-wide text-ink-faint">{t("title")}</h3>
        <button type="button" className={actionClass} disabled={disabled} onClick={onCreate}>
          <Plus className="size-4 text-symbol" />
          {t("create")}
        </button>
        <button type="button" className={actionClass} disabled={disabled} onClick={() => fileRef.current?.click()}>
          <UploadSimple className="size-4 text-symbol" />
          {t("import")}
        </button>
        <input
          ref={fileRef}
          type="file"
          accept=".json,application/json"
          aria-label={t("import")}
          className="hidden"
          onChange={(event) => {
            void importFile(event.target.files?.[0]);
            event.target.value = "";
          }}
        />
      </div>
      {notice && <p role="status" className="px-1 text-sm text-ink-dull">{notice}</p>}
      {themes.length === 0 ? (
        <p className="rounded-lg border border-dashed border-app-line px-4 py-5 text-center text-sm text-ink-dull">{t("empty")}</p>
      ) : (
        <div role="group" aria-label={t("title")} className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,11rem),1fr))] gap-2">
          {themes.map((theme) => {
            const preference = customPreference(theme.id);
            return (
              <div key={theme.id} className={clsx("min-w-0", disabled && "opacity-60")}>
                <ThemeOption
                  id={theme.base}
                  colors={theme.colors as ThemeColors}
                  label={theme.name}
                  selected={active === preference}
                  disabled={disabled}
                  onSelect={() => onSelect(preference)}
                />
                <div className="mt-1 flex justify-end gap-0.5">
                  <IconAction label={t("edit", { name: theme.name })} disabled={disabled} onClick={() => onEdit(theme, false)}><PencilSimple className="size-4" /></IconAction>
                  <IconAction label={t("duplicate", { name: theme.name })} disabled={disabled} onClick={() => onEdit(theme, true)}><Copy className="size-4" /></IconAction>
                  <IconAction label={t("exportOne", { name: theme.name })} disabled={disabled} onClick={() => void exportFile(theme)}><DownloadSimple className="size-4" /></IconAction>
                  <IconAction
                    label={t("delete", { name: theme.name })}
                    disabled={disabled}
                    onClick={() => platform.confirm(t("confirmDelete", { name: theme.name }), (yes) => yes && onDelete(theme))}
                  >
                    <Trash className="size-4" />
                  </IconAction>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
