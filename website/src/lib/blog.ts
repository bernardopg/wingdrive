import { getCollection, type CollectionEntry } from "astro:content";
import { href, type Lang } from "../i18n/strings";

export const labels = {
	en: {
		search: "Search articles", empty: "No articles found. Try another term.", reset: "Clear search", results: "Results",
		lead: "How we build and test WingDrive, from the first measurement to each release.",
		all: "All articles", benchmarks: "Benchmarks", tests: "Tests", engineering: "Engineering", releases: "Releases",
	},
	pt: {
		search: "Buscar artigos", empty: "Nenhum artigo encontrado. Tente outro termo.", reset: "Limpar busca", results: "Resultados",
		lead: "Como desenvolvemos e testamos o WingDrive, da primeira medição a cada lançamento.",
		all: "Todos os artigos", benchmarks: "Benchmarks", tests: "Testes", engineering: "Engenharia", releases: "Lançamentos",
	},
};

export type Post = CollectionEntry<"blog">;
export const slug = (post: Post) => post.id.split("/")[1];
export const link = (lang: Lang, post: Post) => href(lang, "/blog/" + slug(post) + "/");
export const dateLabel = (lang: Lang, date: string) =>
	new Intl.DateTimeFormat(lang === "pt" ? "pt-BR" : "en", { dateStyle: "long", timeZone: "UTC" }).format(new Date(date));

export async function posts(lang: Lang) {
	const entries = await getCollection("blog");
	const byId = new Map(entries.map((entry) => [entry.id, entry]));
	const selected = entries.filter((entry) => entry.id.startsWith(lang + "/"));
	for (const post of selected) {
		const translation = byId.get((lang === "pt" ? "en/" : "pt/") + slug(post));
		if (!translation || translation.data.date !== post.data.date || translation.data.category !== post.data.category) {
			throw new Error("Missing or inconsistent translation for " + post.id);
		}
	}
	return selected.sort((a, b) => b.data.date.localeCompare(a.data.date) || a.id.localeCompare(b.id));
}

export const topics = ["benchmarks", "engineering", "tests", "releases"] as const;
export type Topic = typeof topics[number];
export const topicUrl = (lang: Lang, topic?: Topic) => href(lang, topic ? "/blog/topic/" + topic + "/" : "/blog/");
export const cover = (post: Post, width = 1200) => "/img/blog/" + slug(post) + "-" + width + ".webp";
