import { ShieldCheck } from "@phosphor-icons/react";
import { usePlatform } from "../../contexts/PlatformContext";
import { useLibraryMutation, useLibraryQuery, useWingDriveClient } from "../../contexts/WingDriveContext";
import { useActiveLibraryId } from "../../hooks/useActiveLibraryId";
import { useTranslation } from "../../i18n";
import { SettingsHeader, SettingsSection, SettingsUnavailable, SwitchRow, useAppConfig } from "../components";

// WingDrive ships no telemetry client, so this page states that instead of
// offering a switch that would change nothing.
export function PrivacySettings() {
    const { t } = useTranslation();
    const platform = usePlatform();
    return (
        <div className="space-y-6">
            <SettingsHeader title={t("sections.privacy")} description={t("privacy.description")} />
            <HistorySettings />
            {import.meta.env.VITE_WINGBOT_AVAILABLE === "true" && <BotSettings />}
            <SettingsSection title={t("privacy.telemetry")}>
                <div className="flex gap-3 px-4 py-3">
                    <ShieldCheck className="text-status-success mt-0.5 size-5 shrink-0" weight="fill" />
                    <div className="space-y-2">
                        <p className="text-ink text-sm">{t("privacy.telemetryBody")}</p>
                        <button
                            type="button"
                            onClick={() =>
                                platform.openLink(
                                    "https://github.com/bernardopg/wingdrive/blob/main/SECURITY.md"
                                )
                            }
                            className="text-accent text-xs hover:underline"
                        >
                            {t("privacy.securityPolicy")}
                        </button>
                    </div>
                </div>
            </SettingsSection>
        </div>
    );
}

function HistorySettings() {
    const { t } = useTranslation("settings");
    const id = useActiveLibraryId();
    const client = useWingDriveClient();
    const query = useLibraryQuery(
        { type: "search.workspace", input: null },
        { enabled: !!id, refetchOnMount: "always" }
    );
    const save = useLibraryMutation("search.save_workspace");
    const workspace = query.data;
    if (!id) return null;
    if (!workspace || workspace.library_id !== id)
        return <SettingsUnavailable loading={query.isLoading} retry={() => void query.refetch()} />;
    const update = (limit: number) => {
        if (id !== client.getCurrentLibraryId()) return;
        save.mutate(
            { ...workspace, history_limit: limit, recent: [] },
            { onSettled: () => query.refetch().then(() => {}) }
        );
    };
    return (
        <SettingsSection title={t("privacy.history")}>
            <SwitchRow
                label={t("privacy.remember")}
                hint={t("privacy.rememberHint")}
                checked={workspace.history_limit > 0}
                disabled={save.isPending || query.isFetching}
                onChange={(checked) => update(checked ? 20 : 0)}
            />
            <button
                className="text-accent m-4 text-sm disabled:opacity-50"
                disabled={!workspace.recent.length || save.isPending || query.isFetching}
                onClick={() => update(workspace.history_limit)}
            >
                {t("privacy.clear")}
            </button>
            {save.isError && (
                <p role="alert" className="p-4">
                    {t("saveFailed", { error: save.error.message })}
                </p>
            )}
        </SettingsSection>
    );
}

function BotSettings() {
    const { t } = useTranslation("settings");
    const { config, save, isSaving } = useAppConfig();
    if (!config?.wingbot) return null;
    return (
        <SettingsSection title="Wingbot">
            <SwitchRow
                label={t("privacy.allowBot")}
                hint={t("privacy.botHint")}
                checked={config.wingbot.enabled}
                disabled={isSaving}
                onChange={(wingbot_enabled) => save({ wingbot_enabled })}
            />
        </SettingsSection>
    );
}
