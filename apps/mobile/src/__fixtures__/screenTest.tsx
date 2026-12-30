/// <reference types="bun" />

import { afterEach, beforeEach, mock } from "bun:test";
import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { act, createContext, useContext, useEffect, useRef, type MouseEvent, type ReactNode, type Ref } from "react";
import { createRoot, type Root } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AlertButton, AppStateStatus } from "react-native";
import { asyncStorage } from "../stores/__fixtures__/asyncStorage";

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface NativeProps {
	children?: ReactNode;
	className?: string;
	testID?: string;
	accessibilityLabel?: string;
}

export function View({ children, className, testID, accessibilityLabel, accessibilityValue }: NativeProps & {
	accessibilityValue?: { now: number };
}) {
	return (
		<div className={className} data-testid={testID} aria-label={accessibilityLabel} aria-valuenow={accessibilityValue?.now}>
			{children}
		</div>
	);
}

export function Text({ children, className }: NativeProps) {
	return <span className={className}>{children}</span>;
}

const InsidePressable = createContext(false);
/** A list above a field, also one behind the dialog that holds it, keeps the first tap to close the keyboard. */
const TakesTaps = createContext(false);

function Pressable({ children, className, disabled, onPress, onLongPress, accessibilityLabel, accessibilityState }: Omit<NativeProps, "children"> & {
	children?: ReactNode | ((state: { pressed: boolean }) => ReactNode);
	disabled?: boolean;
	onPress?: (event: MouseEvent) => void;
	onLongPress?: () => void;
	accessibilityState?: { checked?: boolean };
}) {
	if (useContext(InsidePressable)) throw new Error("VoiceOver cannot reach a Pressable inside another one");
	return (
		<div
			role="button"
			aria-checked={accessibilityState?.checked}
			className={className}
			aria-label={accessibilityLabel}
			aria-disabled={disabled}
			onContextMenu={disabled ? undefined : (event) => {
				event.preventDefault();
				event.stopPropagation();
				onLongPress?.();
			}}
			onClick={(event) => {
				event.stopPropagation();
				if (!disabled) onPress?.(event);
			}}
		>
			<InsidePressable.Provider value>
				{typeof children === "function" ? children({ pressed: false }) : children}
			</InsidePressable.Provider>
		</div>
	);
}

function TextInput({ ref, value, defaultValue, placeholder, editable, onChangeText }: {
	ref?: Ref<HTMLInputElement>;
	value?: string;
	defaultValue?: string;
	placeholder?: string;
	editable?: boolean;
	onChangeText?: (text: string) => void;
}) {
	if (useContext(TakesTaps) && editable !== false) throw new Error("A ScrollView above a TextInput needs keyboardShouldPersistTaps");
	return (
		<input
			ref={ref}
			{...(value === undefined ? { defaultValue } : { value })}
			placeholder={placeholder}
			disabled={editable === false}
			onInput={(event) => onChangeText?.(event.currentTarget.value)}
		/>
	);
}

export const alert = mock<(title: string, message?: string, buttons?: AlertButton[]) => void>();
export const openURL = mock(async (_url: string) => {});
export const openSettings = mock(async () => {});
export const permission = mock(async (_permission: string) => "granted");
let appState: AppStateStatus = "active";
const appStateListeners = new Set<(state: AppStateStatus) => void>();
export const removeAppStateListener = mock((listener: (state: AppStateStatus) => void) =>
	appStateListeners.delete(listener),
);

export function changeAppState(state: AppStateStatus) {
	return act(async () => {
		appState = state;
		for (const listener of appStateListeners) listener(state);
	});
}

function FlatList<T>({ data, keyExtractor, renderItem, ListHeaderComponent, ListEmptyComponent, ListFooterComponent, refreshControl, onRefresh }: {
	data?: readonly T[];
	keyExtractor: (item: T, index: number) => string;
	renderItem: (row: { item: T; index: number }) => ReactNode;
	ListHeaderComponent?: ReactNode;
	ListEmptyComponent?: ReactNode;
	ListFooterComponent?: ReactNode;
	refreshControl?: ReactNode;
	onRefresh?: () => void;
}) {
	return <div>
		{onRefresh && <button onClick={onRefresh}>Refresh</button>}
		{refreshControl}
		{ListHeaderComponent}
		{data?.length
			? data.map((item, index) => <div key={keyExtractor(item, index)}>{renderItem({ item, index })}</div>)
			: ListEmptyComponent}
		{ListFooterComponent}
	</div>;
}

function ScrollView({ children, refreshControl, keyboardShouldPersistTaps }: NativeProps & {
	refreshControl?: ReactNode;
	keyboardShouldPersistTaps?: "always" | "handled" | "never";
}) {
	const taken = useContext(TakesTaps) || !keyboardShouldPersistTaps || keyboardShouldPersistTaps === "never";
	return (
		<TakesTaps.Provider value={taken}>
			<div>{refreshControl}{children}</div>
		</TakesTaps.Provider>
	);
}
export const announce = mock<(message: string) => void>();
/** The mode that the phone is in, for the system theme. */
export const phone: { scheme: "dark" | "light" | null } = { scheme: "dark" };
export const setColorScheme = mock<(scheme: string) => void>();
export const platform = { OS: "android", Version: 35, select: (options: { android?: unknown; default?: unknown }) => options.android ?? options.default };

mock.module("react-native", () => ({
	View,
	Text,
	Pressable,
	TouchableOpacity: Pressable,
	TextInput,
	ScrollView,
	FlatList,
	RefreshControl: ({ refreshing, onRefresh }: { refreshing: boolean; onRefresh: () => void }) =>
		<button aria-busy={refreshing} onClick={onRefresh}>Refresh</button>,
	Image: () => null,
	ActivityIndicator: () => <span role="progressbar" />,
	Switch: ({ value, disabled, accessibilityLabel, onValueChange }: {
		value: boolean;
		disabled?: boolean;
		accessibilityLabel?: string;
		onValueChange: (value: boolean) => void;
	}) =>
		<input
			type="checkbox"
			role="switch"
			aria-label={accessibilityLabel}
			disabled={disabled}
			checked={value}
			onChange={(event) => onValueChange(event.target.checked)}
		/>,
	Appearance: { setColorScheme },
	useColorScheme: () => phone.scheme,
	AccessibilityInfo: { announceForAccessibility: announce },
	AppState: {
		get currentState() {
			return appState;
		},
		addEventListener: (_event: string, listener: (state: AppStateStatus) => void) => {
			appStateListeners.add(listener);
			return { remove: () => removeAppStateListener(listener) };
		},
	},
	Linking: { openURL, openSettings },
	PermissionsAndroid: { request: permission, PERMISSIONS: { POST_NOTIFICATIONS: "android.permission.POST_NOTIFICATIONS" } },
	KeyboardAvoidingView: View,
	Keyboard: { addListener: () => ({ remove: () => {} }), dismiss: () => {} },
	Modal: ({ visible = true, children }: NativeProps & { visible?: boolean }) =>
		visible ? <div role="dialog">{children}</div> : null,
	Alert: { alert },
	Platform: platform,
	StyleSheet: { create: <T,>(styles: T) => styles, absoluteFill: {}, absoluteFillObject: {} },
	Dimensions: { get: () => ({ width: 400, height: 800 }) },
}));

export const screenQueryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
const insets = { top: 24, bottom: 16, left: 0, right: 0 };
mock.module("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => insets }));

// Module mocks leak into the test files that run later, so keep the real exports:
// src/i18n imports initReactI18next from this module.
const actualI18next = await import("react-i18next");
mock.module("react-i18next", () => ({
	...actualI18next,
	useTranslation: () => ({
		t: (key: string, values?: Record<string, string>) =>
			key.replace(/\{\{(\w+)\}\}/g, (match, name) => values?.[name] ?? match),
		i18n: { exists: () => false },
	}),
}));

mock.module("@react-native-async-storage/async-storage", () => ({ default: asyncStorage }));

export const copyText = mock<(value: string) => void>();
export const requestCamera = mock(async () => ({ granted: true }));
let cameraUnavailable: (() => void) | undefined;
let scanCode: ((result: { data: string }) => void) | undefined;

mock.module("@react-native-clipboard/clipboard", () => ({ default: { setString: copyText } }));
mock.module("react-native-qrcode-svg", () => ({
	default: ({ value }: { value: string }) => <output aria-label="QR code">{value}</output>,
}));
mock.module("expo-camera", () => ({
	useCameraPermissions: () => [{ granted: false }, requestCamera],
	CameraView: ({ onBarcodeScanned, onMountError, children }: {
		onMountError?: () => void;
		onBarcodeScanned?: typeof scanCode;
		children: ReactNode;
	}) => {
		cameraUnavailable = onMountError;
		scanCode = onBarcodeScanned;
		return <div>{children}</div>;
	},
}));

export const router = { push: mock(), navigate: mock(), replace: mock(), back: mock(), canGoBack: mock(() => true) };
export let routeParams: Record<string, string> = {};
export function setRouteParams(params: Record<string, string>) {
	routeParams = params;
}

// These modules need React Native, Expo, or Metro to load.
mock.module("expo-router", () => ({
	useRouter: () => router,
	useLocalSearchParams: () => routeParams,
	useFocusEffect: (effect: () => void | (() => void)) => useEffect(effect, [effect]),
	useIsFocused: () => true,
	DarkTheme: { dark: true, fonts: {} },
	DefaultTheme: { dark: false, fonts: {} },
	ThemeProvider: ({ value, children }: NativeProps & { value: { dark: boolean; colors: { background: string } } }) =>
		<div data-navigation={value.colors.background}>{children}</div>,
}));
mock.module("expo-status-bar", () => ({ StatusBar: ({ style }: { style: string }) => <i data-status-bar={style} /> }));
mock.module("nativewind", () => ({
	VariableContextProvider: ({ value, children }: NativeProps & { value: Record<string, string> }) =>
		<div data-app={value["--wing-app"]}>{children}</div>,
}));
mock.module("react-native-screens", () => ({
	FullWindowOverlay: ({ children }: NativeProps) => <div role="dialog">{children}</div>,
}));
mock.module("expo-blur", () => ({ BlurView: View }));
mock.module("expo-image", () => ({
	Image: ({ source }: { source?: { uri: string } }) => <img src={source?.uri} />,
}));
mock.module("@callstack/liquid-glass", () => ({ isLiquidGlassSupported: false, LiquidGlassView: View }));
mock.module("@react-native-community/slider", () => ({ default: () => null }));
mock.module("@dev-plugins/react-query", () => ({ useReactQueryDevTools: () => {} }));
const iconNames = [
	"ArrowLeft", "ArrowSquareOut", "ArrowsClockwise", "ArrowsLeftRight", "CaretDown", "CaretRight", "Check", "CheckCircle", "CheckSquare", "CircleIcon", "Clock", "Copy",
	"Desktop", "DeviceMobile", "DotsThreeVertical", "FolderOpen", "FolderPlus", "Folders", "FunnelSimple", "HardDrive", "HardDrives", "Heart",
	"Info", "Laptop", "LinkBreak", "List", "MagnifyingGlass", "MapPin", "MinusCircle", "PaperPlaneTilt", "PencilSimple", "RadioButton",
	"ShareNetwork", "Square", "Tag", "Trash", "Warning", "WarningOctagon", "X",
];
mock.module("phosphor-react-native", () => ({
	...Object.fromEntries(iconNames.map((name) => [name, () => null])),
	CircleNotch: () => <span>Running jobs</span>,
	ListBullets: () => <span>Jobs history</span>,
}));
mock.module("react-native-reanimated", () => ({
	default: { View, Text, ScrollView },
	useSharedValue: (value: number) => useRef({ value }).current,
	useAnimatedScrollHandler: () => undefined,
	useAnimatedStyle: () => undefined,
	withTiming: (value: number) => value,
	withRepeat: (value: number) => value,
	Easing: { out: () => undefined, bezier: () => undefined },
	interpolate: () => 0,
	Extrapolation: { CLAMP: "clamp" },
}));

export function failCameraMount() {
	const listener = cameraUnavailable;
	if (!listener) throw new Error("No camera view mounted");
	return act(async () => listener());
}

export function scanQR(...codes: string[]) {
	const listener = scanCode;
	if (!listener) throw new Error("Camera scanner is closed");
	return act(async () => {
		for (const data of codes) listener({ data });
	});
}

let root: Root | undefined;
let container: HTMLDivElement | undefined;

export const screen = {
	async render(element: ReactNode) {
		if (!container) {
			container = document.createElement("div");
			document.body.append(container);
			root = createRoot(container);
		}
		await act(async () => root?.render(<QueryClientProvider client={screenQueryClient}>{element}</QueryClientProvider>));
	},
	async unmount() {
		await act(async () => root?.unmount());
		container?.remove();
		root = undefined;
		container = undefined;
	},
	text() {
		return container?.textContent ?? "";
	},
	button(label: string) {
		const buttons = container?.querySelectorAll<HTMLElement>('button, [role="button"]');
		const button = [...(buttons ?? [])].find((node) => {
			if (node.getAttribute("aria-label") === label) return true;
			return node.textContent?.trim() === label
				|| [...node.querySelectorAll("span")].some((child) => child.textContent === label && child.closest('[role="button"]') === node)
				|| [...node.querySelectorAll("input")].some((child) => child.placeholder === label && child.closest('[role="button"]') === node);
		});
		if (!button) throw new Error(`Button not found: ${label}`);
		return button;
	},
	async press(label: string) {
		const button = screen.button(label);
		await act(async () => button.click());
	},
	async longPress(label: string) {
		const button = screen.button(label);
		await act(async () => button.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true })));
	},
	async toggle(label: string) {
		const labels = [...(container?.querySelectorAll("span") ?? [])];
		const control = labels.find((node) => node.textContent === label)
			?.closest("div.flex-row")?.querySelector<HTMLInputElement>('[role="switch"]');
		if (!control) throw new Error(`Switch not found: ${label}`);
		await act(async () => control.click());
	},
	switch(label: string) {
		const control = container?.querySelector<HTMLInputElement>(`[role="switch"][aria-label="${label}"]`);
		if (!control) throw new Error(`Switch not found: ${label}`);
		return control;
	},
	/** Severities on screen, in order: `status-ok`, `status-offline`, `status-warning` or `status-error`. */
	statuses() {
		return [...(container?.querySelectorAll<HTMLElement>('[data-testid^="status-"]') ?? [])]
			.map((node) => ({ severity: node.dataset.testid?.slice("status-".length), label: node.getAttribute("aria-label") }));
	},
	async confirmAlert(label: string) {
		const action = alert.mock.lastCall?.[2]?.find((button) => button.text === label)?.onPress;
		if (!action) throw new Error(`Alert action not found: ${label}`);
		await act(async () => action());
	},
	async enter(placeholder: string, text: string) {
		const input = [...(container?.querySelectorAll("input") ?? [])]
			.find((node) => node.type === "text" && node.placeholder === placeholder);
		if (!input) throw new Error(`Input not found: ${placeholder}`);
		await act(async () => {
			input.value = text;
			input.dispatchEvent(new Event("input", { bubbles: true }));
		});
	},
};

export function registerScreen() {
	beforeEach(() => {
		for (const method of Object.values(router)) method.mockClear();
		router.canGoBack.mockReturnValue(true);
		setRouteParams({});
		openURL.mockReset().mockResolvedValue();
		openSettings.mockReset().mockResolvedValue();
		removeAppStateListener.mockClear();
		permission.mockReset().mockResolvedValue("granted");
	});

	afterEach(async () => {
		await screen.unmount();
		appStateListeners.clear();
		appState = "active";
		screenQueryClient.clear();
		alert.mockClear();
		announce.mockClear();
		platform.OS = "android";
		copyText.mockClear();
		requestCamera.mockReset().mockResolvedValue({ granted: true });
		cameraUnavailable = undefined;
		scanCode = undefined;
	});
}
