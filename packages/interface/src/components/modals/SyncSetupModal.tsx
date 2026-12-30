import { useState } from "react";
import { useForm } from "react-hook-form";
import {
  ArrowsClockwise,
  CheckCircle,
  CircleNotch,
  DeviceMobile,
  HourglassMedium,
  Share,
  SignIn,
} from "@phosphor-icons/react";
import {
  accessProblem,
  needsManager,
  type LibrarySyncAction,
  type PairedDeviceInfo,
  type RemoteLibraryInfo,
} from "@wingdrive/ts-client";
import { Button, Dialog, dialogManager, useDialog } from "@wingdrive/primitives";
import { openManageLibrary } from "../Access/ManageLibraryDialog";
import { DIALOG_CLASS, Note, problemText } from "../Access/parts";
import { useLibraryAccess } from "../Access/useAccess";
import { useCoreQuery, useCoreMutation, useWingDriveClient } from "../../contexts/WingDriveContext";
import { useTranslation } from "../../i18n";
import {uiLocale} from "../../i18n";

interface SyncSetupDialogProps {
  id: number;
}

type SyncStep = "select-device" | "choose-action" | "confirm" | "executing";

export function useSyncSetupDialog() {
  return dialogManager.create((props: SyncSetupDialogProps) => (
    <SyncSetupDialog {...props} />
  ));
}

function SyncSetupDialog(props: SyncSetupDialogProps) {
	const { t } = useTranslation("dialogs");
  const dialog = useDialog(props);
  const client = useWingDriveClient();
  const [step, setStep] = useState<SyncStep>("select-device");
  const [selectedDevice, setSelectedDevice] = useState<PairedDeviceInfo | null>(
    null,
  );
  const [selectedAction, setSelectedAction] = useState<"share" | "join" | null>(
    null,
  );
  const [selectedRemoteLibrary, setSelectedRemoteLibrary] =
    useState<RemoteLibraryInfo | null>(null);

  // Get current device info and library
  const { data: coreStatus } = useCoreQuery({
    type: "core.status",
    input: null as any, // Unit type () in Rust = null in JSON
  });

  const currentLibraryId = client.getCurrentLibraryId();
  const currentDeviceId = coreStatus?.device_info.id;

  // Query paired devices
  const pairedDevicesQuery = useCoreQuery({
    type: "network.devices.list",
    input: { connectedOnly: false },
  });

  // Query remote libraries when device is selected
  const discoveryQuery = useCoreQuery(
    {
      type: "network.sync_setup.discover",
      input: { deviceId: selectedDevice?.id || "" },
    },
    {
      enabled: selectedDevice !== null,
      // The other device asks its user when it gets this question, and nothing tells this one
      // about the answer. So an empty list is read again while it is on the screen.
      refetchInterval: (query) =>
        step === "choose-action" && query.state.data?.isOnline && query.state.data.libraries.length === 0
          ? 5000
          : false,
    },
  );

  // Sync setup mutation
  const syncSetupMutation = useCoreMutation("network.sync_setup", {
    onSuccess: () => {
      // Close dialog on success
      dialog.state.open = false;
    },
  });

  const form = useForm();
  const problem = syncSetupMutation.error ? accessProblem(syncSetupMutation.error) : null;
  const isWaiting = step === "executing" && selectedAction === "share" && problem?.kind === "waiting";
  // Who has the library, for what sharing it means and for the end of an open question there.
  const access = useLibraryAccess(currentLibraryId ?? "", {
    enabled: !!currentLibraryId,
    refetchInterval: isWaiting ? 5000 : false,
  }).data;
  const hasArrived = !!access?.devices.some((device) => device.device_id === selectedDevice?.id && device.role);
  const libraryName = access?.library_name ?? "";
  const nameManager = () => {
    dialogManager.setState(props.id, { open: false });
    if (currentLibraryId) void openManageLibrary(currentLibraryId, libraryName);
  };

  const handleDeviceSelect = (device: PairedDeviceInfo) => {
    setSelectedDevice(device);
    setStep("choose-action");
  };

  const handleActionSelect = (
    action: "share" | "join",
    library?: RemoteLibraryInfo,
  ) => {
    setSelectedAction(action);
    if (action === "join" && library) {
      setSelectedRemoteLibrary(library);
    }
    setStep("confirm");
  };

  const handleConfirm = async () => {
    if (
      !selectedDevice ||
      !selectedAction ||
      !currentLibraryId ||
      !currentDeviceId
    )
      return;

    setStep("executing");

    // Build the LibrarySyncAction
    let action: LibrarySyncAction;
    let remoteLibraryId: string | null = null;

    // Get current library info
    const currentLibrary = coreStatus?.libraries.find(
      (lib) => lib.id === currentLibraryId,
    );
    if (selectedAction === "share") {
      action = {
        type: "shareLocalLibrary",
        libraryName: currentLibrary?.name || t("createLibrary.namePlaceholder"),
      };
    } else if (selectedAction === "join" && selectedRemoteLibrary) {
      action = {
        type: "joinRemoteLibrary",
        remoteLibraryId: selectedRemoteLibrary.id,
        remoteLibraryName: selectedRemoteLibrary.name,
      };
      remoteLibraryId = selectedRemoteLibrary.id;
    } else {
      return;
    }

    const data = {
      localDeviceId: currentDeviceId,
      remoteDeviceId: selectedDevice.id,
      localLibraryId: currentLibraryId,
      remoteLibraryId,
      action,
      leaderDeviceId: currentDeviceId, // Deprecated but required
    };

    // Execute sync setup
    syncSetupMutation.mutate(data);
  };

  const renderContent = () => {
    switch (step) {
      case "select-device":
        return (
          <SelectDeviceStep
            devices={pairedDevicesQuery.data?.devices || []}
            isLoading={pairedDevicesQuery.isLoading}
            onSelect={handleDeviceSelect}
          />
        );

      case "choose-action":
        return (
          <ChooseActionStep
            device={selectedDevice!}
            remoteLibraries={discoveryQuery.data?.libraries || []}
            isOnline={discoveryQuery.data?.isOnline || false}
            isLoading={discoveryQuery.isLoading}
            onSelectAction={handleActionSelect}
            onBack={() => setStep("select-device")}
          />
        );

      case "confirm":
        return (
          <ConfirmStep
            device={selectedDevice!}
            action={selectedAction!}
            remoteLibrary={selectedRemoteLibrary}
            startsToManage={!!access && !access.manager_name && !needsManager(access)}
            onBack={() => setStep("choose-action")}
            onConfirm={handleConfirm}
          />
        );

      case "executing":
        return (
          <ExecutingStep
            isLoading={syncSetupMutation.isPending}
            problem={isWaiting && hasArrived ? null : problem}
            device={selectedDevice!}
            isJoining={selectedAction === "join"}
            onNameManager={nameManager}
            onClose={() => dialogManager.setState(props.id, { open: false })}
          />
        );
    }
  };

  return (
    <Dialog
      dialog={dialog}
      form={form}
      title={t("syncSetup.title")}
      description={t("syncSetup.description")}
      icon={<ArrowsClockwise />}
      cancelBtn
      hideButtons
      formClassName={DIALOG_CLASS}
    >
      <div className="min-h-[min(400px,55dvh)]">{renderContent()}</div>
    </Dialog>
  );
}

// Step 1: Select Device
interface SelectDeviceStepProps {
  devices: PairedDeviceInfo[];
  isLoading: boolean;
  onSelect: (device: PairedDeviceInfo) => void;
}

function SelectDeviceStep({
  devices,
  isLoading,
  onSelect,
}: SelectDeviceStepProps) {
  const { t } = useTranslation("dialogs");
  if (isLoading) {
    return (
      <div className="flex h-full items-center justify-center">
        <CircleNotch className="animate-spin" size={32} />
      </div>
    );
  }

  if (devices.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center space-y-4">
        <DeviceMobile size={48} className="text-symbol" />
        <div className="text-center">
          <p className="text-ink-dull">{t("syncSetup.noPairedDevices")}</p>
          <p className="text-sm text-ink-faint">
            {t("syncSetup.pairDeviceFirst")}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <p className="text-sm text-ink-dull">
        {t("syncSetup.selectDevice")}
      </p>
      <div className="space-y-2">
        {devices.map((device) => (
          <button
            key={device.id}
            onClick={() => onSelect(device)}
            className="w-full rounded-lg border border-app-line bg-app-box p-4 text-left transition-colors hover:border-accent hover:bg-app-dark-box"
          >
            <div className="flex items-start justify-between">
              <div className="flex-1">
                <div className="flex items-center gap-2">
                  <DeviceMobile size={20} />
                  <h3 className="font-medium text-ink">{device.name}</h3>
                  {device.isConnected && (
                    <span className="rounded-full bg-status-success px-2 py-0.5 text-xs text-app">
                      {t("syncSetup.connected")}
                    </span>
                  )}
                </div>
                <p className="mt-1 text-sm text-ink-dull">
                  {device.deviceType} • {device.osVersion}
                </p>
                <p className="text-xs text-ink-faint">
                  {t("syncSetup.lastSeen", { date: new Date(device.lastSeen).toLocaleString(uiLocale()) })}
                </p>
              </div>
            </div>
          </button>
        ))}
      </div>
    </div>
  );
}

// Step 2: Choose Action
interface ChooseActionStepProps {
  device: PairedDeviceInfo;
  remoteLibraries: RemoteLibraryInfo[];
  isOnline: boolean;
  isLoading: boolean;
  onSelectAction: (
    action: "share" | "join",
    library?: RemoteLibraryInfo,
  ) => void;
  onBack: () => void;
}

function ChooseActionStep({
  device,
  remoteLibraries,
  isOnline,
  isLoading,
  onSelectAction,
  onBack,
}: ChooseActionStepProps) {
  const { t } = useTranslation("dialogs");
  if (isLoading) {
    return (
      <div className="flex h-full items-center justify-center">
        <CircleNotch className="animate-spin" size={32} />
        <p className="ml-3 text-ink-dull">{t("syncSetup.discoveringLibraries")}</p>
      </div>
    );
  }

  if (!isOnline) {
    return (
      <div className="flex h-full flex-col items-center justify-center space-y-4">
        <DeviceMobile size={48} className="text-symbol" />
        <div className="text-center">
          <p className="text-ink-dull">{t("syncSetup.deviceOffline")}</p>
          <p className="text-sm text-ink-faint">
            {t("syncSetup.mustBeOnline", { name: device.name })}
          </p>
        </div>
        <Button variant="outline" onClick={onBack}>
          {t("common.back")}
        </Button>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div>
        <p className="text-sm text-ink-dull">
          {t("syncSetup.syncingWith")}{" "}
          <span className="font-medium text-ink">{device.name}</span>
        </p>
      </div>

      <div className="space-y-3">
        <h3 className="font-medium text-ink">{t("syncSetup.chooseAction")}</h3>

        {/* Share Local Library */}
        <button
          onClick={() => onSelectAction("share")}
          className="w-full rounded-lg border border-app-line bg-app-box p-4 text-left transition-colors hover:border-accent hover:bg-app-dark-box"
        >
          <div className="flex items-start gap-3">
            <Share size={24} className="mt-1 text-link" />
            <div className="flex-1">
              <h4 className="font-medium text-ink">
                {t("syncSetup.shareMyLibrary")}
              </h4>
              <p className="mt-1 text-sm text-ink-dull">
                {t("syncSetup.shareMyLibraryDescription")}
              </p>
            </div>
          </div>
        </button>

        {/* Join Remote Library */}
        {remoteLibraries.length > 0 ? (
          <div className="space-y-2">
            <h4 className="text-sm font-medium text-ink">
              {t("syncSetup.orJoinLibrary", { name: device.name })}
            </h4>
            {remoteLibraries.map((library) => (
              <button
                key={library.id}
                onClick={() => onSelectAction("join", library)}
                className="w-full rounded-lg border border-app-line bg-app-box p-4 text-left transition-colors hover:border-accent hover:bg-app-dark-box"
              >
                <div className="flex items-start gap-3">
                  <SignIn size={24} className="mt-1 text-link" />
                  <div className="flex-1">
                    <h4 className="font-medium text-ink">{library.name}</h4>
                    <p className="mt-1 text-sm text-ink-dull">
                      {t("syncSetup.filesAndLocations", { files: library.statistics.total_files.toLocaleString(), locations: library.statistics.location_count.toLocaleString() })}
                    </p>
                    <p className="text-xs text-ink-faint">
                      {t("syncSetup.createdDate", { date: new Date(library.createdAt).toLocaleDateString(uiLocale()) })}
                    </p>
                  </div>
                </div>
              </button>
            ))}
          </div>
        ) : (
          <div className="rounded-lg border border-app-line bg-app-box p-4">
            <p className="text-sm text-ink">
              {t("syncSetup.noLibraries", { name: device.name })}
            </p>
            <p role="status" className="mt-1 text-sm text-ink-dull">
              {t("syncSetup.noLibrariesHint", { name: device.name })}
            </p>
          </div>
        )}
      </div>

      <div className="flex justify-start">
        <Button variant="outline" onClick={onBack}>
          {t("common.back")}
        </Button>
      </div>
    </div>
  );
}

// Step 3: Confirm
interface ConfirmStepProps {
  device: PairedDeviceInfo;
  action: "share" | "join";
  remoteLibrary: RemoteLibraryInfo | null;
  /** Sharing makes this computer the manager of the library */
  startsToManage: boolean;
  onBack: () => void;
  onConfirm: () => void;
}

function ConfirmStep({
  device,
  action,
  remoteLibrary,
  startsToManage,
  onBack,
  onConfirm,
}: ConfirmStepProps) {
  const { t } = useTranslation("dialogs");
  return (
    <div className="space-y-6">
      <div className="rounded-lg bg-app-dark-box p-4">
        <h3 className="mb-3 font-medium text-ink">{t("syncSetup.configuration")}</h3>
        <div className="space-y-2 text-sm">
          <div className="flex justify-between">
            <span className="text-ink-dull">{t("syncSetup.remoteDevice")}</span>
            <span className="font-medium text-ink">{device.name}</span>
          </div>
          <div className="flex justify-between">
            <span className="text-ink-dull">{t("syncSetup.action")}</span>
            <span className="font-medium text-ink">
              {action === "share" ? t("syncSetup.shareLibrary") : t("syncSetup.joinRemoteLibrary")}
            </span>
          </div>
          {action === "share" && (
            <div className="flex justify-between">
              <span className="text-ink-dull">{t("syncSetup.gives")}</span>
              <span className="font-medium text-ink">{t("access.roles.editor")}</span>
            </div>
          )}
          {action === "join" && remoteLibrary && (
            <div className="flex justify-between">
              <span className="text-ink-dull">{t("syncSetup.remoteLibrary")}</span>
              <span className="font-medium text-ink">{remoteLibrary.name}</span>
            </div>
          )}
        </div>
      </div>

      <div className="rounded-lg border border-status-warning/30 bg-status-warning/10 p-4">
        <p className="text-sm text-status-warning">
          {action === "share"
            ? t("syncSetup.shareDescription")
            : t("syncSetup.joinDescription")}
        </p>
      </div>
      {action === "share" && <Note>{t("syncSetup.givesHint", { name: device.name })}</Note>}
      {action === "share" && startsToManage && (
        <Note tone="warning">
          <p>{t("access.library.managerAlone")}</p>
          <p>{t("access.manageBreaks")}</p>
        </Note>
      )}

      <div className="flex gap-2">
        <Button variant="outline" onClick={onBack} className="flex-1">
          {t("common.back")}
        </Button>
        <Button variant="accent" onClick={onConfirm} className="flex-1">
          {t("syncSetup.confirmSetup")}
        </Button>
      </div>
    </div>
  );
}

// Step 4: Executing
interface ExecutingStepProps {
  isLoading: boolean;
  problem: ReturnType<typeof accessProblem> | null;
  device: PairedDeviceInfo;
  isJoining: boolean;
  onNameManager: () => void;
  onClose: () => void;
}

function ExecutingStep({ isLoading, problem, device, isJoining, onNameManager, onClose }: ExecutingStepProps) {
  const { t } = useTranslation("dialogs");
  const close = (
    <Button variant="outline" onClick={onClose}>
      {t("access.close")}
    </Button>
  );
  if (isLoading) {
    return (
      <div className="flex h-full flex-col items-center justify-center space-y-4">
        <CircleNotch className="animate-spin" size={48} />
        <p className="text-ink-dull">{t("syncSetup.settingUp")}</p>
      </div>
    );
  }

  if (problem?.kind === "waiting") {
    return (
      <div role="status" className="flex h-full flex-col items-center justify-center space-y-4 text-center">
        <HourglassMedium size={48} className="text-symbol" aria-hidden="true" />
        <div>
          <p className="font-medium text-ink">{t("syncSetup.waitingTitle", { name: device.name })}</p>
          <p className="text-sm text-ink-dull">{t("syncSetup.waitingBody", { name: device.name })}</p>
        </div>
        {close}
      </div>
    );
  }

  if (problem) {
    return (
      <div role="alert" className="flex h-full flex-col items-center justify-center space-y-4 text-center">
        <div>
          <p className="font-medium text-status-error">{t("syncSetup.failed")}</p>
          <p className="text-sm text-ink">
            {problem.kind === "not_let_in"
              ? t(isJoining ? "syncSetup.noLibrariesHint" : "syncSetup.notLetIn", { name: device.name })
              : problem.kind === "other"
                ? problem.text
                : problemText(problem, t)}
          </p>
        </div>
        {problem.kind === "no_manager_yet" && (
          <Button variant="accent" onClick={onNameManager}>
            {t("access.chooseManager")}
          </Button>
        )}
        {close}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col items-center justify-center space-y-4">
      <CheckCircle size={48} className="text-status-success" />
      <div className="text-center">
        <p className="font-medium text-ink">{t("syncSetup.complete")}</p>
        <p className="text-sm text-ink-dull">{t("syncSetup.syncing")}</p>
      </div>
      {close}
    </div>
  );
}
