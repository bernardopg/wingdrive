import {
  NOTIFICATION_CATEGORIES,
  notificationSettings,
  type Alerts,
  type NotificationCategory,
} from "@wingdrive/ts-client";

import { usePlatform } from "../../contexts/PlatformContext";
import { useTranslation } from "../../i18n";
import {
  Notice,
  SettingsHeader,
  SettingsSection,
  SettingsUnavailable,
  Switch,
  SwitchRow,
  useAppConfig,
} from "../components";

/**
 * What this device announces. The settings live in the daemon (`config.app`, `notifications`),
 * so the desktop app, the web UI and the CLI share them; paired devices keep their own.
 */
export function NotificationsSettings() {
  const { t } = useTranslation("settings");
  const platform = usePlatform();
  const { config, save, isSaving, isLoading, refetch } = useAppConfig();
  // The browser shows no system notifications, so the web UI only offers sounds.
  const canNotify = !!platform.showDesktopNotification;

  if (!config) {
    return (
      <>
        <SettingsHeader title={t("sections.notifications")} description={t("notifications.description")} />
        <SettingsUnavailable loading={isLoading} retry={() => void refetch()} />
      </>
    );
  }

  const settings = notificationSettings(config.notifications);
  const saveCategory = (category: NotificationCategory, change: Partial<Alerts>) =>
    void save({ notifications_categories: [{ category, ...change }] });

  return (
    <div className="space-y-6">
      <SettingsHeader title={t("sections.notifications")} description={t("notifications.description")} />
      {!canNotify && <Notice>{t("notifications.unsupported")}</Notice>}

      <SettingsSection title={t("notifications.general")}>
        {canNotify && (
          <SwitchRow
            label={t("notifications.enabled")}
            hint={t("notifications.enabledHint")}
            checked={settings.enabled}
            disabled={isSaving}
            onChange={(value) => void save({ notifications_enabled: value })}
          />
        )}
        {canNotify && (
          <SwitchRow
            label={t("notifications.whileFocused")}
            hint={t("notifications.whileFocusedHint")}
            checked={settings.while_focused}
            disabled={isSaving || !settings.enabled}
            onChange={(value) => void save({ notifications_while_focused: value })}
          />
        )}
        <SwitchRow
          label={t("notifications.sounds")}
          hint={t("notifications.soundsHint")}
          checked={settings.sounds}
          disabled={isSaving}
          onChange={(value) => void save({ notifications_sounds: value })}
        />
        <SwitchRow
          label={t("notifications.interfaceSounds")}
          hint={t("notifications.interfaceSoundsHint")}
          checked={settings.interface_sounds}
          disabled={isSaving || !settings.sounds}
          onChange={(value) => void save({ notifications_interface_sounds: value })}
        />
        <SwitchRow
          label={t("notifications.automatic")}
          hint={t("notifications.automaticHint")}
          checked={settings.automatic_jobs}
          disabled={isSaving || !(settings.sounds || (canNotify && settings.enabled))}
          onChange={(value) => void save({ notifications_automatic_jobs: value })}
        />
      </SettingsSection>

      <SettingsSection title={t("notifications.perTask")} description={t("notifications.perTaskDescription")}>
        <table className="w-full text-sm text-ink">
          <thead>
            <tr className="text-xs text-ink-dull">
              <th scope="col" className="px-3 py-2 text-left font-medium sm:px-4">
                {t("notifications.task")}
              </th>
              {canNotify && (
                <th scope="col" className="w-24 px-2 py-2 text-center font-medium">
                  {t("notifications.notification")}
                </th>
              )}
              <th scope="col" className="w-20 px-2 py-2 text-center font-medium">
                {t("notifications.sound")}
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-app-line border-t border-app-line">
            {NOTIFICATION_CATEGORIES.map((category) => {
              const task = t(`notifications.categories.${category}`);
              const alerts = settings.categories[category];
              return (
                <tr key={category}>
                  <th scope="row" className="px-3 py-2.5 text-left font-medium sm:px-4">
                    {task}
                  </th>
                  {canNotify && (
                    <td className="px-2 py-2.5 text-center">
                      <Switch
                        label={t("notifications.notificationFor", { task })}
                        checked={alerts.notify}
                        disabled={isSaving || !settings.enabled}
                        onChange={(notify) => saveCategory(category, { notify })}
                      />
                    </td>
                  )}
                  <td className="px-2 py-2.5 text-center">
                    <Switch
                      label={t("notifications.soundFor", { task })}
                      checked={alerts.sound}
                      disabled={isSaving || !settings.sounds}
                      onChange={(sound) => saveCategory(category, { sound })}
                    />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </SettingsSection>
    </div>
  );
}
