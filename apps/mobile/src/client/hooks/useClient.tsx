import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React, { useContext, useEffect, useState, ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  LostEvents,
  WingDriveClientContext,
  queryClient,
} from "@wingdrive/ts-client/src/hooks/useClient";
import type { WingDriveClient as SharedClient } from "@wingdrive/ts-client";
import { WingDriveClient } from "../WingDriveClient";
import { View, ActivityIndicator, StyleSheet, Platform } from "react-native";
import { useReactQueryDevTools } from "@dev-plugins/react-query";
import { initializeMobileClient } from "../startup";
import { useColors } from "../../theme/AppTheme";

/**
 * Returns the mobile client.
 *
 * The context is typed with the desktop client class. The mobile client
 * provides the members the shared hooks call (`execute`,
 * `getCurrentLibraryId`, `on`, `off`), so it is stored through a cast here
 * and read back as the mobile type.
 */
export function useWingDriveClient(): WingDriveClient {
  const client = useContext(WingDriveClientContext);
  if (!client) {
    throw new Error("useWingDriveClient must be used within WingDriveProvider");
  }
  return client as unknown as WingDriveClient;
}

interface WingDriveProviderProps {
  children: ReactNode;
  deviceName?: string;
}

/** Names a new device after the phone model, so two phones paired to one desktop differ. */
function defaultDeviceName(): string {
  if (Platform.OS === "android") {
    const { Brand, Model } = Platform.constants;
    return Model.toLowerCase().startsWith(Brand.toLowerCase()) ? Model : `${Brand} ${Model}`;
  }
  // iOS hides the user's device name from apps without a special entitlement.
  return Platform.OS === "ios" && Platform.isPad ? "iPad" : "iPhone";
}

/**
 * Provider component that initializes the WingDrive core
 * and provides the client context to children.
 */
export function WingDriveProvider({
  children,
  deviceName,
}: WingDriveProviderProps) {
  const colors = useColors();
  const [client] = useState(() => new WingDriveClient());
  const [initialized, setInitialized] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Initialize React Query DevTools (Expo plugin) - must be at top before any returns
  useReactQueryDevTools(queryClient);

  useEffect(() => {
    let mounted = true;

    async function init() {
      try {
        const unsubscribeEvents = await initializeMobileClient(client, deviceName ?? defaultDeviceName());

        if (mounted) {
          setInitialized(true);
        }

        // Store unsubscribe for cleanup
        return unsubscribeEvents;
      } catch (e) {
        console.error("[WingDriveProvider] Failed to initialize:", e);
        if (mounted) {
          setError(e instanceof Error ? e.message : "Failed to initialize");
        }
        return null;
      }
    }

    const initPromise = init();

    return () => {
      mounted = false;
      initPromise.then((unsubscribe) => {
        if (unsubscribe) unsubscribe();
      });
      client.destroy();
      // Clear query cache on unmount for clean reset
      queryClient.clear();
    };
  }, [client, deviceName]);

  if (error) {
    return (
      <View style={[styles.container, { backgroundColor: colors.app.DEFAULT }]}>
        <Text style={[styles.errorTitle, { color: colors.status.error }]}>Initialization Error</Text>
        <Text style={[styles.errorText, { color: colors.ink.dull }]}>{error}</Text>
      </View>
    );
  }

  if (!initialized) {
    return (
      <View style={[styles.container, { backgroundColor: colors.app.DEFAULT }]}>
        <ActivityIndicator size="large" color={colors.link} />
        <Text style={[styles.loadingText, { color: colors.ink.dull }]}>Initializing WingDrive...</Text>
      </View>
    );
  }

  return (
    <QueryClientProvider client={queryClient}>
      <WingDriveClientContext.Provider value={client as unknown as SharedClient}>
        <LostEvents />
        {children}
      </WingDriveClientContext.Provider>
    </QueryClientProvider>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    padding: 20,
  },
  loadingText: {
    marginTop: 16,
    fontSize: 16,
  },
  errorTitle: {
    fontSize: 20,
    fontWeight: "bold",
    marginBottom: 8,
  },
  errorText: {
    fontSize: 14,
    textAlign: "center",
  },
});
