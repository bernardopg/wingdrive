import { toast } from "@wingdrive/primitives";
import clsx from "clsx";
import { usePlatform, type AppearanceStatus } from "../../contexts/PlatformContext";
import { useEffect, useId, useState } from "react";
import type { CustomTheme } from "@wingdrive/ts-client";
import { useCoreMutation } from "../../contexts/WingDriveContext";
import { applyTheme, findCustom, readColors, themePreviewClass } from "../../theme/apply";
import { parseColor, toHex } from "../../theme/color";
import { isDarkColor } from "../../theme/derive";
import { takeAppearance, toAppearance } from "../../theme/portable";
import type { ThemeDraft } from "../../theme/themeFile";
import { ADAPTIVE_THEMES, BUILT_IN_THEMES, DEFAULT_THEME, THEME_GROUPS } from "../../theme/themes";
import type { ThemeColors, ThemeToken } from "../../theme/tokens";
import { MyThemes } from "../theme/MyThemes";
import { ThemeEditor } from "../theme/ThemeEditor";
import { ThemeOption } from "../theme/ThemeOption";
import { LANGUAGES, applyLanguage, useTranslation } from "../../i18n";
import { SettingsUnavailable, SettingsHeader, SettingsRow, SettingsSection, errorMessage, inputClass, useAppConfig } from "../components";

export function AppearanceSettings() {
  const { t } = useTranslation();
  const { config, isLoading, isSaving, refetch, save } = useAppConfig();
  const {syncAppearance, appearanceSync} = usePlatform();
  const [busy,setBusy] = useState(false);
  const [notice,setNotice] = useState("");
  const languageId = useId();
  const theme = config?.preferences?.theme || DEFAULT_THEME;
  const language = config?.preferences?.language || "en";
  const customThemes = config?.preferences?.custom_themes ?? [];
  const local = toAppearance({ theme, language, custom_themes: customThemes });
  const saveTheme = useCoreMutation("config.themes.save");
  const deleteTheme = useCoreMutation("config.themes.delete");
  const [editing, setEditing] = useState<{ id: string | null; draft: ThemeDraft } | null>(null);

  const [status, setStatus] = useState<AppearanceStatus>("off");
  useEffect(() => {
    if (!appearanceSync || busy) return;
    let stopped = false;
    const refresh = async () => {
      try {
        const result = await appearanceSync("status");
        if (!stopped) setStatus(result.status);
      } catch {
        if (!stopped) setNotice(t("appearance.failed"));
      }
    };
    void refresh();
    const timer = setInterval(refresh, 5000);
    return () => { stopped = true; clearInterval(timer); };
  }, [appearanceSync, busy, t]);

  const toggleSync = async () => {
    if (!appearanceSync || busy || isSaving) return;
    setBusy(true);
    setNotice("");
    try {
      const result = status === "off"
        ? await appearanceSync("enable", local, t("appearance.enable"))
        : await appearanceSync("disable");
      setStatus(result.status);
    } catch {
      setNotice(t("appearance.failed"));
    } finally {
      setBusy(false);
    }
  };

  const exchange = async (publish: boolean) => {
    if (!syncAppearance || busy || isSaving) return;
    setBusy(true);
    setNotice("");
    try {
      const profile = await syncAppearance(publish ? local : null, t(publish ? "appearance.publish" : "appearance.import"));
      if (!profile) return;
      if (!BUILT_IN_THEMES.includes(profile.theme) || !LANGUAGES.some(l=>l.id===profile.language)) {
        setNotice(t("appearance.failed"));
        return;
      }
      if (!publish) {
        if (!await takeAppearance(profile, local, saveTheme.mutateAsync, async (input) => ({ success: await save(input) }))) return;
        await refetch();
      }
      setNotice(t(publish ? "appearance.published" : "appearance.applied"));
    } catch {
      setNotice(t("appearance.failed"));
    } finally {
      setBusy(false);
    }
  };

  const handleThemeChange = async (themeId: string) => {
    if (themeId !== theme && await save({ theme: themeId })) applyTheme(themeId, customThemes);
  };

  const edit = (id: string | null, name: string, base: string, changed: ThemeColors = {}) => {
    const colors = { ...builtInColors(base), ...changed };
    setEditing({ id, draft: { name, base: isDarkColor(colors.app ?? "#000000") ? "dark" : "light", colors } });
  };
  const editActive = () => {
    const custom = findCustom(theme, customThemes);
    edit(null, t("appearance.custom.newName"), custom?.base ?? theme, custom?.colors);
  };
  const store = async (id: string | null, { name, base, colors }: ThemeDraft) => {
    // The core keeps only what differs, so a better WingDrive Dark also reaches the themes made from it.
    const inherited = builtInColors(base);
    const changed = Object.fromEntries(
      Object.entries(colors).filter(([token, value]) => value !== inherited[token as ThemeToken])
    );
    try {
      await saveTheme.mutateAsync({ id, name, base, colors: changed, activate: true });
      await refetch();
      setEditing(null);
    } catch (error) {
      toast.error(t("saveFailed", { error: errorMessage(error) }));
    }
  };
  const remove = async (custom: CustomTheme) => {
    try {
      await deleteTheme.mutateAsync({ id: custom.id });
      await refetch();
    } catch (error) {
      toast.error(t("saveFailed", { error: errorMessage(error) }));
    }
  };
  const handleLanguageChange = async (next: string) => {
    if (next !== language && await save({ language: next })) applyLanguage(next);
  };

  if (!config) return (
    <div className="space-y-6">
      <SettingsHeader title={t("sections.appearance")} description={t("appearance.description")} />
      <SettingsUnavailable loading={isLoading} retry={() => void refetch()} />
    </div>
  );

  if (editing) return (
    <div className="space-y-6">
      <SettingsHeader title={t(editing.id ? "appearance.editor.editTitle" : "appearance.editor.newTitle")} description={t("appearance.editor.description")} />
      <ThemeEditor
        draft={editing.draft}
        isSaving={saveTheme.isPending}
        onSave={(draft) => void store(editing.id, draft)}
        onCancel={() => setEditing(null)}
      />
    </div>
  );

  return (
    <div className="space-y-6">
      <SettingsHeader title={t("sections.appearance")} description={t("appearance.description")} />

      <SettingsSection title={t("appearance.language")}>
        <SettingsRow label={t("appearance.language")} hint={t("appearance.languageHint")} controlId={languageId}>
          <select
            id={languageId}
            value={language}
            disabled={isSaving}
            onChange={(e) => void handleLanguageChange(e.target.value)}
            className={clsx(inputClass, "sm:w-56")}
          >
            {LANGUAGES.map((option) => (
              <option key={option.id} value={option.id}>
                {option.name}
              </option>
            ))}
          </select>
        </SettingsRow>
      </SettingsSection>

      {syncAppearance && <SettingsSection title={t("appearance.portable")}>
        <div className="space-y-2 p-4 text-sm">
          <p className="text-ink-dull">{t("appearance.sharedHint")}</p>
          {appearanceSync && (
            <div className="flex flex-wrap items-center gap-3">
              <button className="rounded-md bg-accent px-3 py-1.5 font-medium text-accent-ink disabled:opacity-50"
                disabled={busy || isSaving} onClick={() => void toggleSync()}>
                {t(status === "off" ? "appearance.enable" : "appearance.disable")}
              </button>
              {status !== "off" && <span className="text-ink" role="status">{t(`appearance.auto.${status}`)}</span>}
            </div>
          )}
          <div className="flex flex-wrap gap-4 text-accent">
            <button disabled={busy || isSaving} onClick={()=>void exchange(true)}>{t("appearance.publish")}</button>
            <button disabled={busy || isSaving} onClick={()=>void exchange(false)}>{t("appearance.import")}</button>
          </div>
          {notice && <p role="status">{notice}</p>}
        </div>
      </SettingsSection>}

      {THEME_GROUPS.map((group) => (
        <section key={group.id} className="space-y-2">
          <h3 className="px-1 text-xs font-semibold uppercase tracking-wide text-ink-faint">
            {t(`appearance.themeGroups.${group.id}`)}
          </h3>
          <div role="group" aria-label={t(`appearance.themeGroups.${group.id}`)} className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,11rem),1fr))] gap-2">
            {group.themes.map((id) => (
              <ThemeOption
                key={id}
                id={id}
                label={t(`appearance.themes.${id}`)}
                hint={id === "dark" || id === "light" ? t("appearance.default") : undefined}
                adaptiveHint={ADAPTIVE_THEMES.has(id) ? t("appearance.adaptive") : undefined}
                selected={theme === id}
                disabled={isSaving}
                onSelect={() => void handleThemeChange(id)}
              />
            ))}
          </div>
          {group.id === "wingdrive" && (
            <div className="pt-4">
              <MyThemes
                themes={customThemes}
                active={theme}
                disabled={isSaving || saveTheme.isPending || deleteTheme.isPending}
                onSelect={(preference) => void handleThemeChange(preference)}
                onCreate={editActive}
                onEdit={(custom, copy) =>
                  edit(copy ? null : custom.id, copy ? t("appearance.custom.copyName", { name: custom.name }) : custom.name, custom.base, custom.colors)
                }
                onImport={(imported) => edit(null, imported.name, imported.base, imported.colors)}
                onDelete={(custom) => void remove(custom)}
              />
            </div>
          )}
        </section>
      ))}
    </div>
  );
}

/** The colors of a built-in theme as `#rrggbb`, read from the style sheet that draws it. */
function builtInColors(theme: string): ThemeColors {
  const probe = document.createElement("div");
  probe.className = themePreviewClass(theme);
  probe.hidden = true;
  document.body.appendChild(probe);
  const colors = readColors(probe);
  probe.remove();
  return Object.fromEntries(
    Object.entries(colors).map(([token, value]) => {
      const rgb = parseColor(value);
      return [token, rgb ? toHex(rgb) : value];
    })
  );
}
