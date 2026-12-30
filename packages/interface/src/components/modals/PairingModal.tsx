import { useState, useEffect, useRef } from "react";
import {
  QrCode,
  X,
  ArrowsClockwise,
  Check,
  Warning,
  DeviceMobile,
  Copy,
  CaretDown,
} from "@phosphor-icons/react";
import * as Dialog from "@radix-ui/react-dialog";
import { Button } from "@wingdrive/primitives";
import { motion, AnimatePresence } from "framer-motion";
import clsx from "clsx";
import type { TFunction } from "i18next";
import QRCode from "qrcode";
import { pairingProblem } from "@wingdrive/ts-client";
import { DeviceChoiceForm } from "../Access/DeviceChoiceForm";
import { seenQuestions, useHoldQuestions } from "../Access/questionQueue";
import { useDeviceChoice } from "../Access/useAccess";
import { useCoreMutation, useCoreQuery } from "../../contexts/WingDriveContext";
import { useTranslation } from "../../i18n";
import { useInterfaceSound } from "../../hooks/useNotificationSettings";

/** The core sends this for a device whose ID it does not know. */
const NIL_ID = "00000000-0000-0000-0000-000000000000";

interface PairingModalProps {
  isOpen: boolean;
  onClose: () => void;
  mode?: "generate" | "join";
  /** The device this pairing repairs; absent for a new one */
  peerName?: string;
  /** This device lost the record of the pairing, not the other one */
  isForgottenHere?: boolean;
}

export function PairingModal({ isOpen, onClose, mode: initialMode = "generate", peerName, isForgottenHere = false }: PairingModalProps) {
  const playSound = useInterfaceSound();
const { t } = useTranslation("dialogs");
  const [mode, setMode] = useState<"generate" | "join">(initialMode);
  const [joinCode, setJoinCode] = useState("");
  const [joinNodeId, setJoinNodeId] = useState("");

  const generatePairing = useCoreMutation("network.pair.generate");
  const joinPairing = useCoreMutation("network.pair.join");
  const cancelPairing = useCoreMutation("network.pair.cancel");

  const { data: pairingStatus, refetch: refetchStatus } = useCoreQuery({
    type: "network.pair.status",
    input: null,
  });

  // Poll status when in active pairing
  const isPaired = joinPairing.isSuccess;
  useEffect(() => {
    if (!isOpen || isPaired) return;

    const interval = setInterval(() => {
      refetchStatus();
    }, 1000);

    return () => clearInterval(interval);
  }, [isOpen, isPaired, refetchStatus]);

  // The core keeps a finished session for a while. One of an earlier pairing says nothing here.
  const ownSession = pairingStatus?.sessions?.find((session) => session.id === generatePairing.data?.session_id);
  const currentSession = ownSession ?? pairingStatus?.sessions?.find((session) => session.state !== "Completed");

  const handleGenerate = () => {
    generatePairing.mutate({});
  };

  const handleJoin = () => {
    if (!joinCode.trim()) return;
    joinPairing.mutate({
      code: joinCode,
      node_id: joinNodeId.trim() || null,
    });
  };

  const handleCancel = () => {
    if (currentSession) {
      cancelPairing.mutate({ session_id: currentSession.id });
    }
    generatePairing.reset();
    joinPairing.reset();
    setJoinCode("");
    setJoinNodeId("");
  };

  const handleClose = () => {
    handleCancel();
    setPaired(null);
    onClose();
  };

  const copyCode = () => {
    if (generatePairing.data?.code) {
      navigator.clipboard.writeText(generatePairing.data.code);
    }
  };

  // Kept, because the core drops the session while the question below still waits.
  const [paired, setPaired] = useState<{ id: string; name: string | null } | null>(null);
  const joined = joinPairing.data;
  const isCompleted = joinPairing.isSuccess || ownSession?.state === "Completed";
  const newId = joined?.paired_device_id ?? (ownSession?.state === "Completed" ? ownSession.remote_device_id : null);
  const pairedId = newId === NIL_ID ? null : newId;
  useEffect(() => {
    if (!pairedId) return;
    // It is asked about right here, so the notice about older pairings leaves it out.
    seenQuestions.add(`device:${pairedId}`);
    setPaired({ id: pairedId, name: joined?.device_name ?? null });
  }, [pairedId]);
  useEffect(() => {
    if (!isCompleted) return;
    playSound("pairing");
    // Without an ID there is no device to ask about. The list of what waits has it.
    if (pairedId) return;
    const timer = setTimeout(handleClose, 2000);
    return () => clearTimeout(timer);
  }, [isCompleted]);
  useEffect(() => {
    if (!isOpen) setPaired(null);
  }, [isOpen]);
  useHoldQuestions(isOpen);

  // Radix gives the focus back only to a trigger of its own, and this dialog has none.
  const opener = useRef<Element | null>(null);
  const wasOpen = useRef(false);
  if (isOpen && !wasOpen.current) opener.current = document.activeElement;
  wasOpen.current = isOpen;

  if (!isOpen) return null;

  // The portal puts it on the body: inside the top bar the dialog shares its stacking
  // context and the bar's own controls paint over it.
  return (
    <Dialog.Root open onOpenChange={(open) => !open && handleClose()}>
      <Dialog.Portal>
        <Dialog.Overlay asChild>
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            className="fixed inset-0 z-[100] flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm"
          >
            <Dialog.Content
              asChild
              onCloseAutoFocus={(event) => {
                const target = opener.current;
                if (!(target instanceof HTMLElement) || !target.isConnected) return;
                event.preventDefault();
                target.focus({ preventScroll: true });
              }}
            >
              <motion.div
                initial={{ scale: 0.95 }}
                animate={{ scale: 1 }}
                transition={{ duration: 0.2 }}
                className="relative flex w-full max-w-xl max-h-full flex-col bg-app-box border border-app-line rounded-xl shadow-2xl overflow-hidden outline-none"
              >
                {paired ? <PairedQuestion key={paired.id} paired={paired} onClose={handleClose} /> : <>
                {/* Header */}
                <div className="flex items-center justify-between px-6 py-4 border-b border-app-line">
                  <div className="flex items-center gap-3">
                    <DeviceMobile className="size-6 text-link" weight="bold" />
                    <div>
                      <Dialog.Title className="text-lg font-semibold text-ink">{peerName ? t("pairing.againTitle", { name: peerName }) : t("pairing.title")}</Dialog.Title>
                      <Dialog.Description className="text-xs text-ink-dull">{peerName ? t(isForgottenHere ? "pairing.callerDescription" : "pairing.againDescription", { name: peerName }) : t("pairing.description")}</Dialog.Description>
                    </div>
                  </div>
                  <button
                    onClick={handleClose}
                    aria-label={t("pairing.close")}
                    className="p-1.5 hover:bg-app-hover rounded-lg transition-colors"
                  >
                    <X className="size-5 text-symbol" weight="bold" />
                  </button>
                </div>

                {/* Mode Tabs */}
                <div className="flex border-b border-app-line">
                  <button
                    onClick={() => setMode("generate")}
                    className={clsx(
                      "flex-1 px-6 py-3 text-sm font-medium transition-colors",
                      mode === "generate"
                        ? "text-link border-b-2 border-accent"
                        : "text-ink-dull hover:text-ink"
                    )}
                  >
                    {t("pairing.generateCodeTab")}
                  </button>
                  <button
                    onClick={() => setMode("join")}
                    className={clsx(
                      "flex-1 px-6 py-3 text-sm font-medium transition-colors",
                      mode === "join"
                        ? "text-link border-b-2 border-accent"
                        : "text-ink-dull hover:text-ink"
                    )}
                  >
                    {t("pairing.joinWithCode")}
                  </button>
                </div>

                {/* Content */}
                <div className="min-h-0 overflow-y-auto p-6 space-y-6">
                  {mode === "generate" ? (
                    <GenerateMode
                      generatePairing={generatePairing}
                      currentSession={currentSession}
                      onGenerate={handleGenerate}
                      onCancel={handleCancel}
                      onCopyCode={copyCode}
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
                    />
                  )}

                  {/* Success State */}
                  {isCompleted && (
                    <motion.div
                      initial={{ opacity: 0, y: 10 }}
                      animate={{ opacity: 1, y: 0 }}
                      className="flex items-center gap-3 p-4 bg-accent/10 border border-accent/30 rounded-lg"
                    >
                      <Check className="size-5 text-link" weight="bold" />
                      <div className="flex-1">
                        <p className="text-sm font-medium text-link">{t("pairing.success")}</p>
                        <p className="text-xs text-ink-dull mt-0.5">
                          {joinPairing.data ? t("pairing.connectedTo", { name: joinPairing.data.device_name }) : t("pairing.devicePaired")}
                        </p>
                      </div>
                    </motion.div>
                  )}
                </div>
                </>}
              </motion.div>
            </Dialog.Content>
          </motion.div>
        </Dialog.Overlay>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** The end of a pairing, on both devices: what may the new one see? Closing it gives nothing. */
function PairedQuestion({ paired, onClose }: { paired: { id: string; name: string | null }; onClose: () => void }) {
  const { t } = useTranslation("dialogs");
  const state = useDeviceChoice(paired.id, true);
  const content = useRef<HTMLDivElement>(null);
  // The form that had the focus is gone.
  useEffect(() => content.current?.focus(), []);
  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        void state.submit();
      }}
    >
      <div className="flex items-center gap-3 border-b border-app-line px-5 py-3">
        <Check className="size-5 shrink-0 text-status-success" weight="bold" aria-hidden="true" />
        <div className="min-w-0">
          <Dialog.Title className="text-base font-semibold text-ink">{t("access.question")}</Dialog.Title>
          <Dialog.Description className="text-xs text-ink-dull">{t("pairing.success")}</Dialog.Description>
        </div>
      </div>
      <div ref={content} tabIndex={-1} className="min-h-0 overflow-y-auto p-5 outline-none">
        <DeviceChoiceForm state={state} name={paired.name ?? ""} intro="paired" />
      </div>
      <div className="flex justify-end gap-2 border-t border-app-line px-5 py-3">
        <Button type="button" size="md" variant="gray" onClick={onClose}>
          {t(state.saved ? "access.done" : "access.notNow")}
        </Button>
        {state.access && !state.saved && (
          <Button type="submit" size="md" variant="accent" disabled={!state.isChanged || state.isSaving}>
            {t("access.save")}
          </Button>
        )}
      </div>
    </form>
  );
}

function GenerateMode({
  generatePairing,
  currentSession,
  onGenerate,
  onCancel,
  onCopyCode,
}: any) {
  const { t } = useTranslation("dialogs");
  const [showAdvanced, setShowAdvanced] = useState(false);
  const hasCode = generatePairing.data?.code;
  const isLoading = generatePairing.isPending;
  const state = currentSession?.state;

  const copyQRJson = () => {
    if (generatePairing.data?.qr_json) {
      navigator.clipboard.writeText(generatePairing.data.qr_json);
    }
  };

  return (
    <>
      {!hasCode ? (
        <>
          {/* Setup */}
          <div className="space-y-4">
            <div className="flex items-start gap-3 p-4 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
              <div className="size-10 rounded-full bg-accent/10 flex items-center justify-center shrink-0">
                <QrCode className="size-5 text-link" weight="bold" />
              </div>
              <div className="flex-1">
                <h3 className="text-sm font-medium text-ink">{t("pairing.howItWorks")}</h3>
                <p className="text-xs text-ink-dull mt-1">
                  {t("pairing.generateInstructions")}
                </p>
              </div>
            </div>
          </div>

          {/* Generate Button */}
          <button
            onClick={onGenerate}
            disabled={isLoading}
            className={clsx(
              "w-full flex items-center justify-center gap-2 px-4 py-3 rounded-lg font-medium transition-colors",
              isLoading
                ? "bg-accent/50 cursor-not-allowed"
                : "bg-accent hover:bg-accent/90 text-accent-ink"
            )}
          >
            {isLoading && <ArrowsClockwise className="size-5 animate-spin" weight="bold" />}
            {isLoading ? t("pairing.generating") : t("pairing.generateCode")}
          </button>
        </>
      ) : (
        <>
          {/* Generated Code Display */}
          <div className="space-y-4">
            {/* QR Code */}
            <div className="flex flex-col items-center gap-3">
              <p className="text-sm text-ink-dull">{t("pairing.scanWithMobile")}</p>
              <div className="inline-block p-4 bg-white rounded-lg">
                <QRCodeCanvas data={generatePairing.data.qr_json} size={192} />
              </div>
            </div>

            {/* Word Code */}
            <div>
              <label className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2 block">
                {t("pairing.typeManually")}
              </label>
              <div className="relative">
                <div className="p-4 bg-sidebar-box border border-sidebar-line rounded-lg font-mono text-sm text-ink break-all">
                  {generatePairing.data.code}
                </div>
                <button
                  onClick={onCopyCode}
                  className="absolute top-2 right-2 p-2 bg-app-box hover:bg-app-hover border border-app-line rounded-md transition-colors"
                  title={t("pairing.copyCode")}
                >
                  <Copy className="size-4 text-symbol" weight="bold" />
                </button>
              </div>
            </div>

            {/* Node ID for cross-network pairing */}
            {generatePairing.data.node_id && (
              <div>
                <label className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2 block">
                  {t("pairing.crossNetwork")}
                </label>
                <div className="relative">
                  <div className="p-3 bg-sidebar-box border border-sidebar-line rounded-lg font-mono text-xs text-ink break-all">
                    {generatePairing.data.node_id}
                  </div>
                  <button
                    onClick={() => navigator.clipboard.writeText(generatePairing.data.node_id)}
                    className="absolute top-1.5 right-1.5 p-1.5 bg-app-box hover:bg-app-hover border border-app-line rounded-md transition-colors"
                    title={t("pairing.copyNodeId")}
                  >
                    <Copy className="size-3 text-symbol" weight="bold" />
                  </button>
                </div>
                <p className="text-xs text-ink-dull mt-1.5">
                  {t("pairing.shareNodeId")}
                </p>
              </div>
            )}

            {/* Status */}
            <div className="flex items-center gap-2 p-3 bg-app-box/40 rounded-lg border border-app-line">
              <div className="size-2 rounded-full bg-accent animate-pulse" />
              <span className="text-sm text-ink-dull">
                {state === "Broadcasting" || state === "WaitingForConnection"
                  ? t("pairing.waitingForDevice")
                  : state === "Authenticating"
                  ? t("pairing.authenticatingDevice")
                  : state === "ExchangingKeys"
                  ? t("pairing.exchangingEncryptionKeys")
                  : t("pairing.readyToPair")}
              </span>
            </div>

            {/* Advanced Section */}
            <div className="border-t border-app-line pt-4">
              <button
                onClick={() => setShowAdvanced(!showAdvanced)}
                className="flex items-center gap-2 text-xs text-ink-dull hover:text-ink transition-colors mx-auto"
              >
                <span>{t("pairing.advanced")}</span>
                <CaretDown
                  className={clsx("size-3 text-symbol transition-transform", showAdvanced && "rotate-180")}
                  weight="bold"
                />
              </button>

              <AnimatePresence>
                {showAdvanced && (
                  <motion.div
                    initial={{ height: 0, opacity: 0 }}
                    animate={{ height: "auto", opacity: 1 }}
                    exit={{ height: 0, opacity: 0 }}
                    transition={{ duration: 0.15 }}
                    className="overflow-hidden"
                  >
                    <div className="mt-3 space-y-2">
                      <div className="p-3 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
                        <div className="flex items-center justify-between mb-1">
                          <span className="text-xs text-ink-dull">{t("pairing.sessionId")}</span>
                          <button
                            onClick={() => navigator.clipboard.writeText(generatePairing.data.session_id)}
                            className="p-1 hover:bg-app-hover rounded transition-colors"
                          >
                            <Copy className="size-3 text-symbol" weight="bold" />
                          </button>
                        </div>
                        <code className="text-xs text-ink font-mono break-all">
                          {generatePairing.data.session_id}
                        </code>
                      </div>

                      <div className="p-3 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
                        <div className="flex items-center justify-between mb-1">
                          <span className="text-xs text-ink-dull">{t("pairing.qrJson")}</span>
                          <button
                            onClick={copyQRJson}
                            className="p-1 hover:bg-app-hover rounded transition-colors"
                          >
                            <Copy className="size-3 text-symbol" weight="bold" />
                          </button>
                        </div>
                        <code className="text-xs text-ink font-mono break-all line-clamp-2">
                          {generatePairing.data.qr_json}
                        </code>
                      </div>

                      {generatePairing.data.expires_at && (
                        <p className="text-xs text-ink-dull text-center pt-2">
                          {t("pairing.expiresAt", { time: new Date(generatePairing.data.expires_at).toLocaleTimeString() })}
                        </p>
                      )}
                    </div>
                  </motion.div>
                )}
              </AnimatePresence>
            </div>
          </div>

          {/* Cancel Button */}
          <button
            onClick={onCancel}
            className="w-full px-4 py-2.5 text-sm font-medium text-ink-dull hover:text-ink bg-app-box hover:bg-app-hover border border-app-line rounded-lg transition-colors"
          >
            {t("common.cancel")}
          </button>
        </>
      )}

      {/* Error */}
      {generatePairing.isError && (
        <div className="flex items-start gap-2 p-3 bg-status-error/10 border border-status-error/30 rounded-lg">
          <Warning className="size-5 text-status-error shrink-0 mt-0.5" weight="bold" />
          <div className="flex-1">
            <p className="text-sm font-medium text-status-error">{t("pairing.generateFailed")}</p>
            <p className="text-xs text-ink-dull mt-0.5">{describePairingProblem(generatePairing.error, t)}</p>
          </div>
        </div>
      )}
    </>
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
}: any) {
  const { t } = useTranslation("dialogs");
  const isLoading = joinPairing.isPending;
  // A failed session is over, so the form must become editable again.
  const session = currentSession?.state;
  const state = session && typeof session === "object" && "Failed" in session ? undefined : session;

  return (
    <>
      <div className="space-y-4">
        {/* Instructions */}
        <div className="flex items-start gap-3 p-4 bg-sidebar-box/40 rounded-lg border border-sidebar-line">
          <div className="size-10 rounded-full bg-accent/10 flex items-center justify-center shrink-0">
            <QrCode className="size-5 text-link" weight="bold" />
          </div>
          <div className="flex-1">
            <h3 className="text-sm font-medium text-ink">{t("pairing.enterCode")}</h3>
            <p className="text-xs text-ink-dull mt-1">
              {t("pairing.enterCodeInstructions")}
            </p>
          </div>
        </div>

        {/* Code Input */}
        <div>
          <label className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2 block">
            {t("pairing.pairingCode")}
          </label>
          <textarea
            value={joinCode}
            onChange={(e) => setJoinCode(e.target.value)}
            // The words are English, and a phone or browser in another language would correct them.
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            placeholder="brave-lion-sunset-river-eagle-mountain-forest-ocean-thunder-crystal-diamond-phoenix"
            rows={3}
            disabled={isLoading || !!state}
            className="w-full px-4 py-3 bg-sidebar-box border border-sidebar-line rounded-lg text-sm text-ink placeholder:text-ink-faint resize-none focus:outline-none focus:ring-2 focus:ring-accent/50 disabled:opacity-50"
          />
          <p className="text-xs text-ink-dull mt-2">
            {t("pairing.pasteCodeHint")}
          </p>
        </div>

        {/* Node ID Input (optional, for cross-network) */}
        <div>
          <label className="text-xs font-medium text-ink-dull uppercase tracking-wider mb-2 block">
            {t("pairing.nodeId")} <span className="text-ink-faint">{t("common.optional")}</span>
          </label>
          <input
            type="text"
            value={joinNodeId}
            onChange={(e) => setJoinNodeId(e.target.value)}
            placeholder={t("pairing.nodeIdPlaceholder")}
            disabled={isLoading || !!state}
            className="w-full px-4 py-2.5 bg-sidebar-box border border-sidebar-line rounded-lg text-xs text-ink font-mono placeholder:text-ink-faint focus:outline-none focus:ring-2 focus:ring-accent/50 disabled:opacity-50"
          />
          <p className="text-xs text-ink-dull mt-1.5">
            {t("pairing.nodeIdRequired")}
          </p>
        </div>

        {/* Status */}
        {state && (
          <div className="flex items-center gap-2 p-3 bg-app-box/40 rounded-lg border border-app-line">
            <div className="size-2 rounded-full bg-accent animate-pulse" />
            <span className="text-sm text-ink-dull">
              {state === "Scanning" || state === "Connecting"
                ? t("pairing.findingDevice")
                : state === "Authenticating"
                ? t("pairing.authenticating")
                : state === "ExchangingKeys"
                ? t("pairing.exchangingKeys")
                : state === "EstablishingSession"
                ? t("pairing.establishingSession")
                : t("pairing.processing")}
            </span>
          </div>
        )}
      </div>

      {/* Action Buttons */}
      <div className="flex gap-3">
        {state ? (
          <button
            onClick={onCancel}
            className="flex-1 px-4 py-2.5 text-sm font-medium text-ink-dull hover:text-ink bg-app-box hover:bg-app-hover border border-app-line rounded-lg transition-colors"
          >
            {t("common.cancel")}
          </button>
        ) : (
          <>
            <button
              onClick={onCancel}
              className="px-6 py-2.5 text-sm font-medium text-ink-dull hover:text-ink bg-app-box hover:bg-app-hover border border-app-line rounded-lg transition-colors"
            >
              {t("common.clear")}
            </button>
            <button
              onClick={onJoin}
              disabled={isLoading || !joinCode.trim()}
              className={clsx(
                "flex-1 flex items-center justify-center gap-2 px-4 py-2.5 rounded-lg font-medium transition-colors",
                isLoading || !joinCode.trim()
                  ? "bg-accent/50 text-accent-ink/70 cursor-not-allowed"
                  : "bg-accent hover:bg-accent/90 text-accent-ink"
              )}
            >
              {isLoading && <ArrowsClockwise className="size-5 animate-spin" weight="bold" />}
              {isLoading ? t("pairing.joining") : t("pairing.join")}
            </button>
          </>
        )}
      </div>

      {/* Error */}
      {joinPairing.isError && (
        <div className="flex items-start gap-2 p-3 bg-status-error/10 border border-status-error/30 rounded-lg">
          <Warning className="size-5 text-status-error shrink-0 mt-0.5" weight="bold" />
          <div className="flex-1">
            <p className="text-sm font-medium text-status-error">{t("pairing.joinFailed")}</p>
            <p className="text-xs text-ink-dull mt-0.5">{describePairingProblem(joinPairing.error, t)}</p>
          </div>
        </div>
      )}
    </>
  );
}

// QR Code Canvas Component (avoids React version conflicts)
function QRCodeCanvas({ data, size }: { data: string; size: number }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    if (canvasRef.current && data) {
      QRCode.toCanvas(canvasRef.current, data, {
        width: size,
        margin: 1,
        errorCorrectionLevel: "M",
      }).catch((err: unknown) => {
        console.error("Failed to generate QR code:", err);
      });
    }
  }, [data, size]);

  return <canvas ref={canvasRef} />;
}

/** Why a pairing did not work, in the language of the app when the core gives a known reason. */
function describePairingProblem(error: unknown, t: TFunction<"dialogs">): string {
  const problem = pairingProblem(error);
  switch (problem.kind) {
    case "other":
      return problem.text;
    case "word":
      return t("pairing.errors.word", { position: problem.position, word: problem.word });
    case "count":
      return t("pairing.errors.count", { total: problem.count });
    default:
      return t(`pairing.errors.${problem.kind}`);
  }
}
