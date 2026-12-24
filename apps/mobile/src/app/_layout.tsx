import { useState } from 'react';
import { Appearance } from 'react-native';
import { Stack, ThemeProvider } from 'expo-router';
import { StatusBar } from 'expo-status-bar';
import { GestureHandlerRootView } from 'react-native-gesture-handler';
import { SafeAreaProvider } from 'react-native-safe-area-context';
import { WingDriveProvider } from '../client';
import { JobAlerts } from '../components/JobAlerts';
import { WingdropGate } from '../components/wingdrop/WingdropGate';
import { AppResetContext } from '../contexts';
import { colors } from '../theme/colors';
import { navigationTheme } from '../theme/navigation';
import '../global.css';
// Side-effect import: with inlineRequires, a named import of i18n would only run on first use, after
// the first LocalizedText had already rendered without an i18next instance.
import '../i18n';

// The app only has WingDrive Dark. Without this, a phone in light mode draws light system bars, alerts and keyboard.
Appearance.setColorScheme('dark');

export default function RootLayout() {
  const [resetKey, setResetKey] = useState(0);

  const resetApp = () => {
    setResetKey((prev) => prev + 1);
  };

  return (
    <GestureHandlerRootView style={{ flex: 1, backgroundColor: colors.app.DEFAULT }}>
      <StatusBar style="light" />
      <SafeAreaProvider>
        <AppResetContext.Provider value={{ resetApp }}>
          <WingDriveProvider key={resetKey}>
            <ThemeProvider value={navigationTheme}>
              <Stack screenOptions={{ headerShown: false }}>
                <Stack.Screen name="(drawer)" />
                <Stack.Screen
                  name="search"
                  options={{
                    presentation: 'modal',
                    animation: 'slide_from_bottom'
                  }}
                />
                <Stack.Screen
                  name="jobs"
                  options={{
                    presentation: 'modal',
                    animation: 'slide_from_bottom'
                  }}
                />
              </Stack>
            </ThemeProvider>
            <WingdropGate />
            <JobAlerts />
          </WingDriveProvider>
        </AppResetContext.Provider>
      </SafeAreaProvider>
    </GestureHandlerRootView>
  );
}
