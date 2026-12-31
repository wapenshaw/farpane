// For the documents of docs/ that are pages here too: the first heading goes, as the page has
// it, their links to each other lead to the pages, and the others to GitHub.
import type { MarkdownInstance } from "astro";
import { repo } from "./release";

const pages: Record<string, string> = { "GUIDE.md": "/guide", "PRIVACY.md": "/privacy" };

export async function html(document: MarkdownInstance<object>): Promise<string> {
  return (await document.compiledContent())
    .replace(/<h1[\s\S]*?<\/h1>/, "")
    // The commits in the changelog.
    .replace(/ \(<a [^>]*>[0-9a-f]{7}<\/a>\)/g, "")
    .replace(/href="(?!https?:|#|\/)([^"]+)"/g, (_, path) => `href="${pages[path] ?? new URL(path, `${repo}/blob/main/docs/`).href}"`);
}
