import { readFileSync } from "node:fs";
import { describe, expect, test } from "bun:test";
import fixture from "./__fixtures__/sidecar-addresses.json";
import { sidecarUrl } from "./sidecarUrl";

const generated = readFileSync(
	new URL("./generated/types.ts", import.meta.url),
	"utf8",
);

/** The members of a string union in the generated client. */
function union(name: string): string[] {
	const line = generated.match(new RegExp(`export type ${name} = (.*);`));
	return Array.from(line![1]!.matchAll(/"([^"]+)"/g), (match) => match[1]!);
}

/** The fields of the generated `WingPath` sidecar variant, with their types. */
function sidecarFields(): Record<string, string> {
	const body = generated.match(/\(\{ Sidecar: \{([\s\S]*?)\n\} \}\)/)![1]!;
	return Object.fromEntries(
		Array.from(body.matchAll(/^\t(\w+): (\w+),$/gm), (match) => [
			match[1]!,
			match[2]!,
		]),
	);
}

describe("sidecar addresses shared with the Rust core", () => {
	test("the generated types describe exactly the addresses the core accepts", () => {
		expect(sidecarFields()).toEqual({
			content_id: "string",
			kind: "SidecarKind",
			variant: "SidecarVariant",
			format: "SidecarFormat",
		});
		const addresses = fixture.accepted.map((entry) => entry.address.Sidecar);
		for (const address of addresses) {
			expect(Object.keys(address)).toEqual(Object.keys(sidecarFields()));
		}
		expect(new Set(addresses.map(({ kind }) => kind))).toEqual(
			new Set(union("SidecarKind")),
		);
		expect(new Set(addresses.map(({ format }) => format))).toEqual(
			new Set(union("SidecarFormat")),
		);
	});

	test("the preview URL escapes each part and keeps it through a URL parser", () => {
		for (const entry of fixture.accepted) {
			const { content_id, kind, variant, format } =
				entry.address.Sidecar;
			const url = sidecarUrl("http://127.0.0.1:9420", "lib-1", {
				contentId: content_id,
				kind,
				variant,
				format,
			});
			expect(url).toBe(
				`http://127.0.0.1:9420/sidecar/lib-1/${entry.route}`,
			);
			const parsed = new URL(url!);
			expect(parsed.search + parsed.hash).toBe("");
			expect(
				parsed.pathname.split("/").slice(2).map(decodeURIComponent),
			).toEqual(["lib-1", content_id, kind, `${variant}.${format}`]);
		}
	});

	test("a missing identity gives no URL", () => {
		const whole = {
			contentId: "c",
			kind: "thumb",
			variant: "grid@1x",
			format: "webp",
		};
		expect(sidecarUrl(null, "lib", whole)).toBeNull();
		expect(sidecarUrl("http://host", null, whole)).toBeNull();
		for (const part of ["contentId", "kind", "variant", "format"]) {
			expect(
				sidecarUrl("http://host", "lib", { ...whole, [part]: "" }),
			).toBeNull();
		}
	});

	test("the address changes when the file is made again, and only then", () => {
		const address = {
			contentId: "c",
			kind: "thumb",
			variant: "grid@1x",
			format: "webp",
			updatedAt: "2026-12-29T10:20:30.123456789Z",
		};
		const first = sidecarUrl("http://host", "lib", address, "token");
		expect(first).toBe(
			"http://host/sidecar/lib/c/thumb/grid@1x.webp?v=20261229T102030123456789Z&token=token",
		);
		expect(sidecarUrl("http://host", "lib", { ...address }, "token")).toBe(first);
		const updatedAt = "2026-12-29T10:20:30.123456790Z";
		const second = sidecarUrl("http://host", "lib", { ...address, updatedAt });
		expect(second).toContain("?v=20261229T102030123456790Z");
	});

	test("the desktop session token is added only when there is one", () => {
		const address = {
			contentId: "c",
			kind: "thumb",
			variant: "what?#",
			format: "webp",
		};
		const bare = "http://host/sidecar/lib/c/thumb/what%3F%23.webp";
		expect(sidecarUrl("http://host", "lib", address)).toBe(bare);
		expect(sidecarUrl("http://host", "lib", address, "a&b")).toBe(
			`${bare}?token=a%26b`,
		);
	});
});
