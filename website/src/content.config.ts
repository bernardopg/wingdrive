import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";

const docs = defineCollection({
	loader: glob({ pattern: "**/*.md", base: "./src/content/docs" }),
	schema: z.object({
		title: z.string(),
		description: z.string(),
		order: z.number(),
		group: z.string(),
	}),
});

const blog = defineCollection({
	loader: glob({ pattern: "{en,pt}/*.md", base: "./src/content/blog" }),
	schema: z.object({
		title: z.string().min(1),
		description: z.string().min(1),
		date: z.iso.date(),
		category: z.enum(["benchmarks", "tests", "engineering", "releases"]),
	}),
});

export const collections = { docs, blog };
