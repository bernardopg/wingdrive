import { LocalizedText as Text } from "../i18n/LocalizedText";
import React, { useRef, useState, useEffect } from "react";
import { Keyboard, KeyboardAvoidingView, View, Modal, Pressable, TextInput, ScrollView, type ScrollViewInstance, ActivityIndicator, Alert } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { CameraView, useCameraPermissions } from "./PairingCamera";
import QRCode from "react-native-qrcode-svg";
import Clipboard from "@react-native-clipboard/clipboard";
import { useQueryClient } from "@tanstack/react-query";
import { useCoreAction, useCoreQuery } from "../client";
import { useAccessStore } from "../stores/access";
import { refreshAccess } from "./access/useAccess";
import { useTranslation } from "react-i18next";
import { describePairingProblem, followedSession, joinSessionState, knownSessions, manualPairingInput, scannedPairingInput, type KnownSessions } from "./pairingLogic";
import { useColors } from "../theme/AppTheme";

interface PairingPanelProps {
  isOpen: boolean;
  onClose: () => void;
  initialMode?: "generate" | "join";
}

export function PairingPanel({
  isOpen,
  onClose,
  initialMode = "generate",
}: PairingPanelProps) {
  const { t } = useTranslation("common");
  const insets = useSafeAreaInsets();
  const [mode, setMode] = useState<"generate" | "join">(initialMode);
  const [joinCode, setJoinCode] = useState("");
  const [joinNodeId, setJoinNodeId] = useState("");
  const [showScanner, setShowScanner] = useState(false);
  const scroll = useRef<ScrollViewInstance>(null);
  const [permission, requestPermission] = useCameraPermissions();

  const generatePairing = useCoreAction("network.pair.generate");
  const joinPairing = useCoreAction("network.pair.join");
  const cancelPairing = useCoreAction("network.pair.cancel");

  const { data: pairingStatus, refetch: refetchStatus } = useCoreQuery(
    "network.pair.status",
    null,
  );

  // What the core listed when the panel opened. `null` until a read that began after that ends:
  // the cached status can be from before an earlier pairing completed.
  const [known, setKnown] = useState<KnownSessions | null>(null);

  // Poll status when in active pairing
  useEffect(() => {
    if (!isOpen) return;

    let closed = false;
    const read = async () => {
      const { data, isError, isFetching } = await refetchStatus();
      // Still fetching: the next read replaced this one, and `data` is the cached list.
      if (closed || !data || isError || isFetching) return;
      setKnown((before) => before ?? knownSessions(data.sessions));
    };
    void read();
    const interval = setInterval(() => void read(), 1000);

    return () => {
      closed = true;
      clearInterval(interval);
      setKnown(null);
    };
  }, [isOpen, refetchStatus]);

  // The keyboard takes half the screen, and "Join" is the last thing in the form.
  useEffect(() => {
    if (!isOpen || mode !== "join") return;
    const shown = Keyboard.addListener("keyboardDidShow", () => scroll.current?.scrollToEnd());
    return () => shown.remove();
  }, [isOpen, mode]);

  const ownSession = generatePairing.data?.session_id;
  const currentSession = followedSession(pairingStatus?.sessions, known, ownSession);

  const handleGenerate = () => {
    generatePairing.mutate({});
  };

  const handleJoin = () => {
    const input = manualPairingInput(joinCode, joinNodeId);
    if (input) joinPairing.mutate(input);
  };

  const handleCancel = () => {
    const session = ownSession ?? currentSession?.id;
    if (session) cancelPairing.mutate({ session_id: session });
    // The list still has it until the next read.
    if (known && pairingStatus) setKnown(knownSessions(pairingStatus.sessions));
    generatePairing.reset();
    joinPairing.reset();
    setJoinCode("");
    setJoinNodeId("");
    setShowScanner(false);
  };

  // A code generated on one tab keeps its session alive, and that session locked the other
  // tab's form ("Processing...") until it expired. Switching tabs now ends it.
  const switchMode = (next: "generate" | "join") => {
    if (next === mode) return;
    if ((ownSession || currentSession) && currentSession?.state !== "Completed") {
      handleCancel();
    }
    setMode(next);
  };

  const handleClose = () => {
    handleCancel();
    onClose();
  };

  const copyCode = () => {
    if (generatePairing.data?.code) {
      Clipboard.setString(generatePairing.data.code);
      Alert.alert(t("Copied"), t("Pairing code copied to clipboard"));
    }
  };

  const handleQRScan = (data: string) => {
    const scanned = scannedPairingInput(data);
    if (!scanned) return false;
    setJoinCode(scanned.words);
    setShowScanner(false);
    joinPairing.mutate(scanned.input);
    return true;
  };

  const openScanner = async () => {
    if (!permission?.granted) {
      const result = await requestPermission();
      if (!result.granted) {
        Alert.alert(
          t("Camera Permission"),
          t("Camera access is required to scan QR codes"),
        );
        return;
      }
    }
    setShowScanner(true);
  };

  const isCompleted =
    currentSession?.state === "Completed" || joinPairing.isSuccess;

  useEffect(() => {
    if (isCompleted) {
      const timer = setTimeout(() => {
        handleClose();
      }, 2000);
      return () => clearTimeout(timer);
    }
    // handleClose changes every render (status polls each second); the timer starts once per completion.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isCompleted]);

  // Pairing gives no access, so the next question is what the new device may see. `AccessGate`
  // asks it, in turn with an offer of files that may come at the same moment.
  const queryClient = useQueryClient();
  const pairedId =
    joinPairing.data?.paired_device_id ??
    (currentSession?.state === "Completed" ? currentSession.remote_device_id : undefined);
  useEffect(() => {
    if (!isOpen || !pairedId) return;
    Keyboard.dismiss();
    useAccessStore.getState().ask([pairedId]);
    void refreshAccess(queryClient);
  }, [isOpen, pairedId, queryClient]);

  if (!isOpen) return null;

  return (
    <Modal
      visible={isOpen}
      animationType="slide"
      transparent
      onRequestClose={handleClose}
    >
      <KeyboardAvoidingView behavior="padding" className="flex-1 bg-black/50">
        <View
          className="flex-1 bg-app-box rounded-t-3xl overflow-hidden"
          style={{ marginTop: insets.top + 40 }}
        >
          {/* Header */}
          <View className="px-6 py-4 border-b border-app-line">
            <View className="flex-row items-center justify-between">
              <View>
                <Text className="text-lg font-semibold text-ink">
                  Device Pairing
                </Text>
                <Text className="text-xs text-ink-dull mt-0.5">
                  Connect another device to share files
                </Text>
              </View>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={t("Close")}
                hitSlop={8}
                onPress={handleClose}
                className="p-2 active:bg-app-hover rounded-lg"
              >
                <Text className="text-ink-dull text-xl">✕</Text>
              </Pressable>
            </View>
          </View>

          {/* Mode Tabs */}
          <View className="flex-row border-b border-app-line">
            <Pressable
              accessibilityRole="tab"
              accessibilityState={{ selected: mode === "generate" }}
              onPress={() => switchMode("generate")}
              className={`flex-1 px-6 py-3 ${
                mode === "generate" ? "border-b-2 border-accent" : ""
              }`}
            >
              <Text
                className={`text-sm font-medium text-center ${
                  mode === "generate" ? "text-link" : "text-ink-dull"
                }`}
              >
                Generate Code
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="tab"
              accessibilityState={{ selected: mode === "join" }}
              onPress={() => switchMode("join")}
              className={`flex-1 px-6 py-3 ${
                mode === "join" ? "border-b-2 border-accent" : ""
              }`}
            >
              <Text
                className={`text-sm font-medium text-center ${
                  mode === "join" ? "text-link" : "text-ink-dull"
                }`}
              >
                Join with Code
              </Text>
            </Pressable>
          </View>

          {/* Content */}
          <ScrollView
            ref={scroll}
            className="flex-1"
            keyboardShouldPersistTaps="handled"
            contentContainerStyle={{
              padding: 24,
              paddingBottom: insets.bottom + 24,
            }}
          >
            {mode === "generate" ? (
              <GenerateMode
                generatePairing={generatePairing}
                currentSession={currentSession}
                onGenerate={handleGenerate}
                onCancel={handleCancel}
                onCopyCode={copyCode}
              />
            ) : showScanner ? (
              <ScannerMode
                onScan={handleQRScan}
                onClose={() => setShowScanner(false)}
              />
            ) : (
              <JoinMode
                joinCode={joinCode}
                setJoinCode={setJoinCode}
                joinNodeId={joinNodeId}
                setJoinNodeId={setJoinNodeId}
                joinPairing={joinPairing}
                currentSession={currentSession}
                onJoin={handleJoin}
                onCancel={handleCancel}
                onOpenScanner={openScanner}
              />
            )}

            {/* Success State */}
            {isCompleted && (
              <View className="flex-row items-center gap-3 p-4 bg-accent/10 border border-accent/30 rounded-lg mt-6">
                <Text className="text-link text-xl">✓</Text>
                <View className="flex-1">
                  <Text className="text-sm font-medium text-link">
                    Pairing successful!
                  </Text>
                  <Text className="text-xs text-ink-dull mt-0.5">
                    {joinPairing.data
                      ? t("Connected to {{device}}", { device: joinPairing.data.device_name })
                      : "Device paired"}
                  </Text>
                </View>
              </View>
            )}
          </ScrollView>
        </View>
      </KeyboardAvoidingView>
    </Modal>
  );
}

function GenerateMode({
  generatePairing,
  currentSession,
  onGenerate,
  onCancel,
  onCopyCode,
}: any) {
  const { t } = useTranslation("common");
  const colors = useColors();
  const hasCode = generatePairing.data?.code;
  const isLoading = generatePairing.isPending;
  const state = currentSession?.state;

  return (
    <View className="gap-6">
      {!hasCode ? (
        <>
          {/* Info */}
          <View className="flex-row gap-3 p-4 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
            <View className="w-10 h-10 rounded-full bg-accent/10 items-center justify-center">
              <Text className="text-link text-xl">◊</Text>
            </View>
            <View className="flex-1">
              <Text className="text-sm font-medium text-ink">How it works</Text>
              <Text className="text-xs text-ink-dull mt-1">
                Generate a secure code to share with another device. They'll
                scan or enter the code to connect.
              </Text>
            </View>
          </View>

          {/* Generate Button */}
          <Pressable
            accessibilityRole="button"
            onPress={onGenerate}
            disabled={isLoading}
            className={`flex-row items-center justify-center gap-2 px-4 py-3 rounded-lg ${
              isLoading ? "bg-accent/50" : "bg-accent active:bg-accent/90"
            }`}
          >
            {isLoading && <ActivityIndicator size="small" color={colors.accent.ink} />}
            <Text className="text-accent-ink font-medium">
              {isLoading ? "Generating..." : "Generate Pairing Code"}
            </Text>
          </Pressable>
        </>
      ) : (
        <>
          {/* QR Code */}
          <View className="items-center gap-3">
            <Text className="text-sm text-ink-dull">
              Scan with mobile device
            </Text>
            <View className="p-4 bg-white rounded-lg">
              <QRCode value={generatePairing.data.qr_json} size={200} />
            </View>
          </View>

          {/* Word Code */}
          <View>
            <Text className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2">
              Or type manually:
            </Text>
            <View className="p-4 bg-sidebar-box border border-sidebar-line rounded-lg">
              <Text className="font-mono text-sm text-ink">
                {generatePairing.data.code}
              </Text>
            </View>
            <Pressable
              accessibilityRole="button"
              onPress={onCopyCode}
              className="mt-2 p-2 bg-app-box border border-app-line rounded-lg active:bg-app-hover"
            >
              <Text className="text-sm text-ink-dull text-center">
                Copy Code
              </Text>
            </Pressable>
          </View>

          {/* Status */}
          {state && (
            <View className="flex-row items-center gap-2 p-3 bg-app-box/40 rounded-lg border border-app-line">
              <View className="w-2 h-2 rounded-full bg-accent" />
              <Text className="text-sm text-ink-dull">
                {state === "Broadcasting" || state === "WaitingForConnection"
                  ? "Waiting for device to connect..."
                  : state === "Authenticating"
                    ? "Authenticating device..."
                    : state === "ExchangingKeys"
                      ? "Exchanging encryption keys..."
                      : "Ready to pair"}
              </Text>
            </View>
          )}

          {/* Cancel Button */}
          <Pressable
            accessibilityRole="button"
            onPress={onCancel}
            className="px-4 py-2.5 bg-app-box border border-app-line rounded-lg active:bg-app-hover"
          >
            <Text className="text-sm font-medium text-ink-dull text-center">
              Cancel
            </Text>
          </Pressable>
        </>
      )}

      {/* Error */}
      {generatePairing.isError && (
        <View className="flex-row gap-2 p-3 bg-status-error/10 border border-status-error/30 rounded-lg">
          <Text className="text-status-error text-xl">⚠</Text>
          <View className="flex-1">
            <Text className="text-sm font-medium text-status-error">
              Failed to generate code
            </Text>
            <Text className="text-xs text-ink-dull mt-0.5">
              {describePairingProblem(generatePairing.error, t)}
            </Text>
          </View>
        </View>
      )}
    </View>
  );
}

function JoinMode({
  joinCode,
  setJoinCode,
  joinNodeId,
  setJoinNodeId,
  joinPairing,
  currentSession,
  onJoin,
  onCancel,
  onOpenScanner,
}: any) {
  const colors = useColors();
  const { t } = useTranslation("common");
  const isLoading = joinPairing.isPending;
  const { failure, state } = joinSessionState(currentSession?.state);

  return (
    <View className="gap-6">
      {/* Instructions */}
      <View className="flex-row gap-3 p-4 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
        <View className="w-10 h-10 rounded-full bg-accent/10 items-center justify-center">
          <Text className="text-link text-xl">◊</Text>
        </View>
        <View className="flex-1">
          <Text className="text-sm font-medium text-ink">
            Enter pairing code
          </Text>
          <Text className="text-xs text-ink-dull mt-1">
            Scan the QR code or enter the 12-word code from the other device.
          </Text>
        </View>
      </View>

      {/* QR Scanner Button */}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t("Scan QR Code")}
        onPress={onOpenScanner}
        disabled={isLoading || !!state}
        className={`flex-row items-center justify-center gap-2 px-4 py-3 rounded-lg border-2 border-dashed ${
          isLoading || state
            ? "border-app-line bg-app-box/50"
            : "border-accent bg-accent/10 active:bg-accent/20"
        }`}
      >
        <Text
          className={`text-xl ${
            isLoading || state ? "text-ink-faint" : "text-link"
          }`}
        >
          📷
        </Text>
        <Text
          className={`font-medium ${
            isLoading || state ? "text-ink-faint" : "text-link"
          }`}
        >
          Scan QR Code
        </Text>
      </Pressable>

      {/* Code Input */}
      <View>
        <Text className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2">
          Or Enter Code Manually
        </Text>
        <TextInput
          value={joinCode}
          onChangeText={setJoinCode}
          // The words are English, and a keyboard in another language would correct them.
          autoCapitalize="none"
          autoCorrect={false}
          spellCheck={false}
          placeholder={t("brave-lion-sunset-river-eagle-mountain...")}
          placeholderTextColor={colors.ink.faint}
          editable={!isLoading && !state}
          multiline
          numberOfLines={3}
          className="px-4 py-3 bg-sidebar-box border border-sidebar-line rounded-lg text-sm text-ink"
          style={{ textAlignVertical: "top" }}
        />
        <Text className="text-xs text-ink-dull mt-2">
          Paste the full code or type the 12 words separated by hyphens
        </Text>
      </View>

      {/* Node ID Input */}
      <View>
        <Text className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2">
          Node ID <Text className="text-ink-faint">(optional)</Text>
        </Text>
        <TextInput
          value={joinNodeId}
          onChangeText={setJoinNodeId}
          autoCapitalize="none"
          autoCorrect={false}
          spellCheck={false}
          placeholder={t("For cross-network pairing")}
          placeholderTextColor={colors.ink.faint}
          editable={!isLoading && !state}
          className="px-4 py-2.5 bg-sidebar-box border border-sidebar-line rounded-lg text-xs text-ink font-mono"
        />
      </View>

      {/* Status */}
      {failure && (
        <View className="p-3 bg-status-error/10 rounded-lg border border-status-error/30">
          <Text className="text-sm text-status-error">
            {t("Pairing failed: {{reason}}", { reason: describePairingProblem(failure, t) })}
          </Text>
        </View>
      )}
      {state && (
        <View className="flex-row items-center gap-2 p-3 bg-app-box/40 rounded-lg border border-app-line">
          <View className="w-2 h-2 rounded-full bg-accent" />
          <Text className="text-sm text-ink-dull">
            {state === "Scanning" || state === "Connecting"
              ? "Finding device..."
              : state === "Authenticating"
                ? "Authenticating..."
                : state === "ExchangingKeys"
                  ? "Exchanging keys..."
                  : state === "EstablishingSession"
                    ? "Establishing secure session..."
                    : "Processing..."}
          </Text>
        </View>
      )}

      {/* Action Buttons */}
      <View className="flex-row gap-3">
        {state ? (
          <Pressable
            accessibilityRole="button"
            onPress={onCancel}
            className="flex-1 px-4 py-2.5 bg-app-box border border-app-line rounded-lg active:bg-app-hover"
          >
            <Text className="text-sm font-medium text-ink-dull text-center">
              Cancel
            </Text>
          </Pressable>
        ) : (
          <>
            <Pressable
              accessibilityRole="button"
              onPress={onCancel}
              className="px-6 py-2.5 bg-app-box border border-app-line rounded-lg active:bg-app-hover"
            >
              <Text className="text-sm font-medium text-ink-dull text-center">
                Clear
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              onPress={onJoin}
              disabled={isLoading || !joinCode.trim()}
              className={`flex-1 flex-row items-center justify-center gap-2 px-4 py-2.5 rounded-lg ${
                isLoading || !joinCode.trim()
                  ? "bg-accent/50"
                  : "bg-accent active:bg-accent/90"
              }`}
            >
              {isLoading && <ActivityIndicator size="small" color={colors.accent.ink} />}
              <Text className="text-accent-ink font-medium">
                {isLoading ? "Joining..." : "Join"}
              </Text>
            </Pressable>
          </>
        )}
      </View>

      {/* Error */}
      {joinPairing.isError && (
        <View className="flex-row gap-2 p-3 bg-status-error/10 border border-status-error/30 rounded-lg">
          <Text className="text-status-error text-xl">⚠</Text>
          <View className="flex-1">
            <Text className="text-sm font-medium text-status-error">
              Failed to join
            </Text>
            <Text className="text-xs text-ink-dull mt-0.5">
              {describePairingProblem(joinPairing.error, t)}
            </Text>
          </View>
        </View>
      )}
    </View>
  );
}

function ScannerMode({
  onScan,
  onClose,
}: {
  onScan: (data: string) => boolean;
  onClose: () => void;
}) {
  const { t } = useTranslation("common");
  const accepted = React.useRef(false);

  const handleBarCodeScanned = ({ data }: { data: string }) => {
    if (!accepted.current) accepted.current = onScan(data);
  };

  return (
    <View className="flex-1 -mx-6 -my-6">
      <CameraView
        style={{ flex: 1 }}
        facing="back"
        barcodeScannerSettings={{
          barcodeTypes: ["qr"],
        }}
        onBarcodeScanned={handleBarCodeScanned}
        onMountError={() => {
          onClose();
          Alert.alert(t("Camera Permission"), t("Camera unavailable. Enter the pairing code manually."));
        }}
      >
        <View className="flex-1 items-center justify-center">
          <View className="w-64 h-64 border-2 border-accent rounded-lg" />
          <Text className="text-white text-center mt-4 px-6">
            {t("Point camera at QR code")}
          </Text>
        </View>
      </CameraView>

      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t("Close")}
        hitSlop={8}
        onPress={onClose}
        className="absolute top-4 right-4 p-3 bg-black/50 rounded-full"
      >
        <Text className="text-white text-xl">✕</Text>
      </Pressable>
    </View>
  );
}
