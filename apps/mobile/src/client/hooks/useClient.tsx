import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React, { useContext, useEffect, useState, ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  WingDriveClientContext,
  queryClient,
} from "@wingdrive/ts-client/src/hooks/useClient";
import type { WingDriveClient as SharedClient } from "@wingdrive/ts-client";
import type { AppConfigOutput, Event } from "@wingdrive/ts-client/src/generated/types";
import { WingDriveClient } from "../WingDriveClient";
import { View, ActivityIndicator, StyleSheet, Platform } from "react-native";
import AsyncStorage from "@react-native-async-storage/async-storage";
import { usePreferencesStore } from "../../stores/preferences";
import { useSidebarStore } from "../../stores/sidebar";
import { useReactQueryDevTools } from "@dev-plugins/react-query";
import { applyStartupLanguage } from "../../i18n";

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
  const [client] = useState(() => new WingDriveClient());
  const [initialized, setInitialized] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Initialize React Query DevTools (Expo plugin) - must be at top before any returns
  useReactQueryDevTools(queryClient);

  useEffect(() => {
    let mounted = true;

    async function init() {
      try {
        await client.initialize(deviceName ?? defaultDeviceName());
        try {
          const config = await client.coreQuery<AppConfigOutput>(
            "config.app.get",
            null,
          );
          await applyStartupLanguage(config?.preferences?.language);
        } catch {
          await applyStartupLanguage(null);
        }

        // // Subscribe to core logs AFTER core is initialized
        // console.log("[WingDriveProvider] Subscribing to core logs...");
        // unsubscribeLogs = WingMobileCore.addLogListener((log) => {
        // 	console.log("[WingDriveProvider] RAW LOG RECEIVED:", log);
        // 	try {
        // 		const logData = JSON.parse(log.body);
        // 		console.log(`[CORE ${logData.level}] ${logData.target}: ${logData.message}`);
        // 	} catch (e) {
        // 		console.error("[WingDriveProvider] Failed to parse log:", log.body);
        // 	}
        // });
        // console.log("[WingDriveProvider] Log listener subscribed");

        // Load persisted library ID from storage and validate it exists
        const storedData = await AsyncStorage.getItem("wingdrive-sidebar");
        let storedLibraryId: string | null = null;

        if (storedData) {
          const parsed = JSON.parse(storedData);
          storedLibraryId = parsed.state?.currentLibraryId || null;
        }

        // Fetch available libraries to validate the stored library ID
        try {
          const libraries = await client.coreQuery("libraries.list", {
            include_stats: false,
          });

          if (libraries && Array.isArray(libraries) && libraries.length > 0) {
            // Check if stored library ID exists in the list
            const storedLibraryExists =
              storedLibraryId &&
              libraries.some((lib) => lib.id === storedLibraryId);

            if (storedLibraryExists) {
              console.log(
                "[WingDriveProvider] Restoring library ID:",
                storedLibraryId,
              );
              client.setCurrentLibrary(storedLibraryId);
            } else {
              // Stored library doesn't exist, auto-select first library
              const firstLibrary = libraries[0];
              console.log(
                storedLibraryId
                  ? "[WingDriveProvider] Stored library no longer exists, auto-selecting first library:"
                  : "[WingDriveProvider] Auto-selecting first library:",
                firstLibrary.name,
                firstLibrary.id,
              );
              client.setCurrentLibrary(firstLibrary.id);

              // Save to AsyncStorage for next time
              await AsyncStorage.setItem(
                "wingdrive-sidebar",
                JSON.stringify({
                  state: {
                    currentLibraryId: firstLibrary.id,
                    collapsedGroups: [],
                  },
                }),
              );
            }
          } else {
            console.warn(
              "[WingDriveProvider] No libraries available to auto-select",
            );
          }
        } catch (error) {
          console.error(
            "[WingDriveProvider] Failed to fetch/validate libraries:",
            error,
          );
        }

        // Subscribe to core events for auto-switching on synced library creation
        const unsubscribeEvents = await client.subscribe((event: Event) => {
          // Check if this is a LibraryCreated event from sync
          if (
            typeof event === "object" &&
            "LibraryCreated" in event &&
            (event as any).LibraryCreated.source === "Sync"
          ) {
            const { id, name } = (event as any).LibraryCreated;

            // Check user preference for auto-switching
            const autoSwitchEnabled =
              usePreferencesStore.getState().autoSwitchOnSync;

            if (autoSwitchEnabled) {
              console.log(
                `[Auto-Switch] Received synced library "${name}", switching...`,
              );

              // Update client state
              client.setCurrentLibrary(id);

              // Update sidebar store (persisted to AsyncStorage)
              useSidebarStore.getState().setCurrentLibrary(id);
            } else {
              console.log(
                `[Auto-Switch] Received synced library "${name}", but auto-switch is disabled`,
              );
            }
          }
        });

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
      <View style={styles.container}>
        <Text style={styles.errorTitle}>Initialization Error</Text>
        <Text style={styles.errorText}>{error}</Text>
      </View>
    );
  }

  if (!initialized) {
    return (
      <View style={styles.container}>
        <ActivityIndicator size="large" color="#2599FF" />
        <Text style={styles.loadingText}>Initializing WingDrive...</Text>
      </View>
    );
  }

  return (
    <QueryClientProvider client={queryClient}>
      <WingDriveClientContext.Provider value={client as unknown as SharedClient}>
        {children}
      </WingDriveClientContext.Provider>
    </QueryClientProvider>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    backgroundColor: "hsl(235, 15%, 13%)",
    alignItems: "center",
    justifyContent: "center",
    padding: 20,
  },
  loadingText: {
    color: "hsl(235, 10%, 70%)",
    marginTop: 16,
    fontSize: 16,
  },
  errorTitle: {
    color: "#ff5555",
    fontSize: 20,
    fontWeight: "bold",
    marginBottom: 8,
  },
  errorText: {
    color: "hsl(235, 10%, 70%)",
    fontSize: 14,
    textAlign: "center",
  },
});
