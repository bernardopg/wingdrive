import { href, type Lang } from "../i18n/strings";
import { labels, link, posts } from "./blog";

const xml = (text: string) => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

export async function feed(lang: Lang, site: URL) {
	const items = (await posts(lang)).map((post) => {
		const url = xml(new URL(link(lang, post), site).href);
		return `<item><title>${xml(post.data.title)}</title><link>${url}</link><guid>${url}</guid>
			<description>${xml(post.data.description)}</description>
			<category>${labels[lang][post.data.category]}</category>
			<pubDate>${new Date(post.data.date).toUTCString()}</pubDate></item>`;
	});
	return new Response(`<?xml version="1.0" encoding="UTF-8"?>
		<rss version="2.0"><channel><title>WingDrive Blog</title>
		<link>${new URL(href(lang, "/blog/"), site).href}</link>
		<language>${lang === "pt" ? "pt-BR" : "en"}</language>
		<description>${xml(labels[lang].lead)}</description>
		${items.join("\n")}</channel></rss>`, { headers: { "Content-Type": "application/rss+xml; charset=utf-8" } });
}
