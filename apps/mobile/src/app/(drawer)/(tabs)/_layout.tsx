import { Platform } from 'react-native';
import { NativeTabs } from 'expo-router/native-tabs';
import { useTranslation } from 'react-i18next';
import { useColors } from '../../../theme/AppTheme';

export default function TabLayout() {
  const colors = useColors();
  const { t } = useTranslation("common");
  return (
    <NativeTabs
      // CRITICAL: sem background custom no iOS preserva o efeito liquid glass
      backgroundColor={Platform.OS === 'ios' ? undefined : colors.sidebar.DEFAULT}
      disableTransparentOnScrollEdge={true}
      tintColor={colors.link}
      indicatorColor={colors.sidebar.selected}
      rippleColor={colors.sidebar.selected}
      iconColor={Platform.OS === 'android' ? {
        default: colors.symbol.DEFAULT,
        selected: colors.symbol.active
      } : undefined}
      labelStyle={Platform.OS === 'android' ? {
        default: { color: colors.sidebar.inkDull },
        selected: { color: colors.sidebar.ink }
      } : undefined}
    >
      <NativeTabs.Trigger name="overview">
        <NativeTabs.Trigger.Label>{t("Overview")}</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="square.grid.2x2" md="grid_view" />
      </NativeTabs.Trigger>

      <NativeTabs.Trigger name="browse">
        <NativeTabs.Trigger.Label>{t("Browse")}</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="folder" md="folder" />
      </NativeTabs.Trigger>

      <NativeTabs.Trigger name="network">
        <NativeTabs.Trigger.Label>{t("Network")}</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="network" md="devices" />
      </NativeTabs.Trigger>

      <NativeTabs.Trigger name="settings">
        <NativeTabs.Trigger.Label>{t("Settings")}</NativeTabs.Trigger.Label>
        <NativeTabs.Trigger.Icon sf="gearshape" md="settings" />
      </NativeTabs.Trigger>
    </NativeTabs>
  );
}
