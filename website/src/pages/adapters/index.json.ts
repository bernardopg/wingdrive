import type { APIRoute } from "astro";
import { signedIndex } from "../../i18n/adapters";

// A mirror of the registry's signed index at https://wingdrive.org/adapters/index.json. The app
// can point WINGDRIVE_STORE_INDEX_URL here; it still checks the signature with its built-in keys.
export const GET: APIRoute = async () => {
	const signed = await signedIndex();
	return new Response(signed ? new Uint8Array(signed.index) : "", {
		headers: { "Content-Type": "application/json" },
	});
};
