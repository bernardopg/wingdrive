import { requireNativeView } from "expo";
import { PermissionsAndroid, View, StyleSheet, type ViewProps } from "react-native";
interface CameraProps extends ViewProps {
  onBarcodeScanned: (result: { data: string }) => void;
  onMountError: () => void;
}

const NativeCamera = requireNativeView<ViewProps & {
  onCode: (event: { nativeEvent: { data: string } }) => void;
  onUnavailable: () => void;
}>("PairingCamera");

export function useCameraPermissions() {
  return [null, async () => {
    const camera = PermissionsAndroid.PERMISSIONS.CAMERA;
    const granted = await PermissionsAndroid.check(camera) ||
      (await PermissionsAndroid.request(camera)) === PermissionsAndroid.RESULTS.GRANTED;
    return { granted };
  }] as const;
}

export function CameraView({ children, style, onBarcodeScanned, onMountError }: CameraProps) {
  return (
    <View style={style}>
      <NativeCamera
        style={StyleSheet.absoluteFill}
        onCode={({ nativeEvent }) => onBarcodeScanned(nativeEvent)}
        onUnavailable={onMountError}
      />
      {children}
    </View>
  );
}
