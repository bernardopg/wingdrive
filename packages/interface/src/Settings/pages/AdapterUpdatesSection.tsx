import { useCoreQuery } from "../../contexts/WingDriveContext";
import { useTranslation } from "../../i18n";
import { SettingsRow, SettingsSection, SwitchRow, useAppConfig } from "../components";

/**
 * Adapter updates in Settings > General: how many installed adapters have one, and the daemon's
 * `adapter_updates` settings (check, notify, install by themselves). The settings live in the
 * daemon, so the CLI and the web UI share them.
 */
export function AdapterUpdatesSection() {
  const { t } = useTranslation();
  const { config, save, isSaving } = useAppConfig();
  const { data: store } = useCoreQuery({ type: "adapters.store.list", input: {} });
  const settings = config?.adapter_updates;
  if (!settings) return null;
  const pending = store?.updates ?? 0;

  return (
    <SettingsSection title={t("general.adapterUpdates.title")}>
      <SettingsRow
        label={
          pending > 0
            ? t("general.adapterUpdates.pending", { count: pending })
            : t("general.adapterUpdates.none")
        }
      >
        {null}
      </SettingsRow>
      <SwitchRow
        label={t("general.adapterUpdates.check")}
        hint={t("general.adapterUpdates.checkHint")}
        checked={settings.check}
        disabled={isSaving}
        onChange={(value) => void save({ adapter_updates_check: value })}
      />
      <SwitchRow
        label={t("general.adapterUpdates.notify")}
        hint={t("general.adapterUpdates.notifyHint")}
        checked={settings.notify}
        disabled={isSaving || !settings.check}
        onChange={(value) => void save({ adapter_updates_notify: value })}
      />
      <SwitchRow
        label={t("general.adapterUpdates.autoInstall")}
        hint={t("general.adapterUpdates.autoInstallHint")}
        checked={settings.auto_install}
        disabled={isSaving || !settings.check}
        onChange={(value) => void save({ adapter_updates_auto_install: value })}
      />
    </SettingsSection>
  );
}
