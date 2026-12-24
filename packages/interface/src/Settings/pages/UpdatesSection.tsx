import { useCallback, useEffect, useState } from "react";
import clsx from "clsx";
import {
  usePlatform,
  type AvailableUpdate,
  type DesktopSettings,
  type UpdaterInfo,
} from "../../contexts/PlatformContext";
import { useTranslation } from "../../i18n";
import { SettingsUnavailable, SettingsRow, SettingsSection, SwitchRow, buttonClass, errorMessage } from "../components";

type CheckState =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "upToDate" }
  | { kind: "available"; update: AvailableUpdate }
  | { kind: "installing"; percent: number | null }
  | { kind: "failed"; error: string };

/**
 * Updates in Settings > General. Copies installed by a package manager (the AUR
 * packages, the `.deb`) say so and offer nothing to download, because an update
 * written behind pacman or apt would leave their database wrong.
 */
export function UpdatesSection({
  desktopSettings,
  onSettingChange,
  settingsBusy = false,
}: {
  desktopSettings: DesktopSettings | null;
  settingsBusy?: boolean;
  onSettingChange: (value: boolean) => void;
}) {
  const { t } = useTranslation();
  const platform = usePlatform();
  const [info, setInfo] = useState<UpdaterInfo | null>(null);
  const [state, setState] = useState<CheckState>({ kind: "idle" });

  const [loadFailed, setLoadFailed] = useState(false);
  const load = useCallback(async () => {
    if (!platform.getUpdaterInfo) return;
    setLoadFailed(false);
    try {
      setInfo(await platform.getUpdaterInfo());
    } catch {
      setLoadFailed(true);
    }
  }, [platform]);
  useEffect(() => { void load(); }, [load]);
  if (!platform.getUpdaterInfo && !info) return null;
  if (!info) return (
    <SettingsSection title={t("general.updates.title")}>
      <div className="p-3">
        <SettingsUnavailable loading={!loadFailed} retry={() => void load()} />
      </div>
    </SettingsSection>
  );

  const check = async () => {
    if (!platform.checkForUpdate) return;
    setState({ kind: "checking" });
    try {
      const update = await platform.checkForUpdate();
      setState(update ? { kind: "available", update } : { kind: "upToDate" });
    } catch (error) {
      setState({ kind: "failed", error: errorMessage(error) });
    }
  };

  const install = async () => {
    if (!platform.installUpdate) return;
    setState({ kind: "installing", percent: null });
    try {
      await platform.installUpdate(({ downloaded, total }) =>
        setState({
          kind: "installing",
          percent: total ? Math.min(100, Math.round((downloaded / total) * 100)) : null,
        }),
      );
    } catch (error) {
      setState({ kind: "failed", error: errorMessage(error) });
    }
  };

  const status = (() => {
    switch (state.kind) {
      case "checking":
        return t("general.updates.checking");
      case "upToDate":
        return t("general.updates.upToDate");
      case "available":
        return info.channel === "self_update"
          ? t("general.updates.available", { version: state.update.version })
          : t("general.updates.availableElsewhere", { version: state.update.version });
      case "installing":
        return state.percent === null
          ? t("general.updates.installing")
          : t("general.updates.downloading", { percent: state.percent });
      case "failed":
        return t("general.updates.failed", { error: state.error });
      default:
        return null;
    }
  })();

  const busy = state.kind === "checking" || state.kind === "installing";

  return (
    <SettingsSection title={t("general.updates.title")}>
      <SettingsRow
        label={t("general.updates.version", { version: info.current_version })}
        hint={
          status ? (
            <span role="status">{status}</span>
          ) : info.channel === "self_update" ? (
            t("general.updates.selfHint")
          ) : info.channel === "package_manager" ? (
            t("general.updates.packageManagerHint")
          ) : (
            t("general.updates.unsupportedHint")
          )
        }
      >
        {platform.checkForUpdate &&
          (info.channel === "self_update" && state.kind === "available" ? (
            <button
              type="button"
              onClick={install}
              className={clsx(buttonClass, "bg-accent text-accent-ink hover:bg-accent-deep")}
            >
              {t("general.updates.install")}
            </button>
          ) : (
            <button type="button" onClick={check} disabled={busy} className={`${buttonClass} bg-app-button text-ink hover:bg-app-hover`}>
              {t("general.updates.check")}
            </button>
          ))}
      </SettingsRow>
      {desktopSettings && (
        <SwitchRow
          label={t("general.updates.automatic")}
          hint={t("general.updates.automaticHint")}
          checked={desktopSettings.check_for_updates}
          disabled={settingsBusy}
          onChange={onSettingChange}
        />
      )}
    </SettingsSection>
  );
}
