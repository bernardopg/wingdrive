/// <reference types="bun" />

import { afterEach, mock } from "bun:test";
import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { act, type MouseEvent, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { asyncStorage } from "../stores/__fixtures__/asyncStorage";

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface NativeProps {
	children?: ReactNode;
	className?: string;
	testID?: string;
}

export function View({ children, className, testID }: NativeProps) {
	return <div className={className} data-testid={testID}>{children}</div>;
}

export function Text({ children, className }: NativeProps) {
	return <span className={className}>{children}</span>;
}

function Pressable({ children, className, disabled, onPress }: NativeProps & {
	disabled?: boolean;
	onPress?: (event: MouseEvent) => void;
}) {
	return (
		<div
			role="button"
			className={className}
			aria-disabled={disabled}
			onClick={disabled ? undefined : onPress}
		>
			{children}
		</div>
	);
}

function TextInput({ value, placeholder, editable, onChangeText }: {
	value?: string;
	placeholder?: string;
	editable?: boolean;
	onChangeText?: (text: string) => void;
}) {
	return (
		<input
			value={value ?? ""}
			placeholder={placeholder}
			disabled={editable === false}
			onInput={(event) => onChangeText?.(event.currentTarget.value)}
		/>
	);
}

export const alert = mock();
const platform = { OS: "android", Version: 35, select: (options: { android?: unknown; default?: unknown }) => options.android ?? options.default };

mock.module("react-native", () => ({
	View,
	Text,
	Pressable,
	TouchableOpacity: Pressable,
	TextInput,
	ScrollView: View,
	FlatList: () => null,
	Image: () => null,
	ActivityIndicator: () => <span role="progressbar" />,
	Switch: () => null,
	Modal: ({ visible, children }: NativeProps & { visible: boolean }) =>
		visible ? <div role="dialog">{children}</div> : null,
	Alert: { alert },
	Platform: platform,
	StyleSheet: { create: <T,>(styles: T) => styles, absoluteFillObject: {} },
	Dimensions: { get: () => ({ width: 400, height: 800 }) },
}));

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
let scanCode: ((result: { data: string }) => void) | undefined;

mock.module("@react-native-clipboard/clipboard", () => ({ default: { setString: copyText } }));
mock.module("react-native-qrcode-svg", () => ({
	default: ({ value }: { value: string }) => <output aria-label="QR code">{value}</output>,
}));
mock.module("expo-camera", () => ({
	useCameraPermissions: () => [{ granted: false }, requestCamera],
	CameraView: ({ onBarcodeScanned, children }: {
		onBarcodeScanned?: typeof scanCode;
		children: ReactNode;
	}) => {
		scanCode = onBarcodeScanned;
		return <div>{children}</div>;
	},
}));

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
		await act(async () => root?.render(element));
	},
	text() {
		return container?.textContent ?? "";
	},
	button(label: string) {
		const buttons = container?.querySelectorAll<HTMLElement>('[role="button"]');
		const button = [...(buttons ?? [])].find((node) => {
			if (node.querySelector('[role="button"]')) return false;
			return node.textContent?.trim() === label
				|| [...node.querySelectorAll("span")].some((child) => child.textContent === label)
				|| [...node.querySelectorAll("input")].some((child) => child.placeholder === label);
		});
		if (!button) throw new Error(`Button not found: ${label}`);
		return button;
	},
	async press(label: string) {
		const button = screen.button(label);
		await act(async () => button.click());
	},
	async enter(placeholder: string, text: string) {
		const input = [...(container?.querySelectorAll("input") ?? [])]
			.find((node) => node.placeholder === placeholder);
		if (!input) throw new Error(`Input not found: ${placeholder}`);
		await act(async () => {
			input.value = text;
			input.dispatchEvent(new Event("input", { bubbles: true }));
		});
	},
};

afterEach(async () => {
	await act(async () => root?.unmount());
	container?.remove();
	root = undefined;
	container = undefined;
	alert.mockClear();
	copyText.mockClear();
	requestCamera.mockReset().mockResolvedValue({ granted: true });
	scanCode = undefined;
});
