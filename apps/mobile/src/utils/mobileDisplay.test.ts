import { expect, test } from "bun:test";
import { byteValue, formatBytes } from "./formatBytes";
import { imageSource } from "./imageSource";

test("formats bytes at binary unit boundaries for storage and job progress", () => {
	expect(byteValue(0)).toEqual({ value: "0", unit: "B" });
	expect(byteValue(1023)).toEqual({ value: "1023.0", unit: "B" });
	expect(byteValue(1024)).toEqual({ value: "1.0", unit: "KB" });
	expect(formatBytes(1024 ** 3 * 1.25)).toBe("1.3 GB");
	expect(formatBytes(1024 ** 5)).toBe("1.0 PB");
});

test("passes Metro asset IDs through and wraps web URLs as native image sources", () => {
	expect(imageSource(17)).toBe(17);
	expect(imageSource("https://example.test/phone.webp")).toEqual({ uri: "https://example.test/phone.webp" });
});
