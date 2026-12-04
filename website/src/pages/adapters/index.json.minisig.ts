import type { APIRoute } from "astro";
import { signedIndex } from "../../i18n/adapters";

// The minisign signature of /adapters/index.json, from the registry release of the same sequence.
export const GET: APIRoute = async () => {
	const signed = await signedIndex();
	return new Response(signed?.signature ?? "", {
		headers: { "Content-Type": "text/plain; charset=utf-8" },
	});
};
