"""Check the static articles, language switch, metadata and RSS against one another."""

from datetime import date
from email.utils import parsedate_to_datetime
from html.parser import HTMLParser
import json
from pathlib import Path
import xml.etree.ElementTree as ET


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.links = set()
        self.canonical = None
        self.schema = None
        self.in_schema = False
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if tag == "a":
            self.links.add(fields.get("href"))
        if tag == "link" and fields.get("rel") == "canonical":
            self.canonical = fields["href"]
        if tag == "script" and fields.get("type") == "application/ld+json":
            self.in_schema = True

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_schema = False

    def handle_data(self, data):
        if self.in_schema:
            self.schema = json.loads(data)


def check(prefix, other):
    root = Path("dist") / prefix.lstrip("/") / "blog"
    index = Page(root / "index.html")
    feed = ET.parse(root / "rss.xml")
    articles = sorted(root.glob("*/index.html"))
    assert articles
    items = feed.findall("channel/item")
    assert len(items) == len(articles)
    dates = [parsedate_to_datetime(item.findtext("pubDate")).date() for item in items]
    assert dates == sorted(dates, reverse=True)
    by_url = {item.findtext("link"): item for item in items}
    for path in articles:
        slug = path.parent.name
        post = Page(path)
        local = f"{prefix}/blog/{slug}/"
        assert local in index.links, local
        assert f"{other}/blog/{slug}/" in post.links, local
        assert post.canonical == "https://wingdrive.org" + local
        item = by_url[post.canonical]
        assert item.findtext("guid") == post.canonical
        assert post.schema["@type"] == "BlogPosting"
        cover = f"/img/blog/{slug}-1200.webp"
        assert post.schema["image"] == "https://wingdrive.org" + cover
        for width in (600, 1200):
            assert (Path("dist/img/blog") / f"{slug}-{width}.webp").is_file()
        topic = next(link for link in post.links if link and link.startswith(f"{prefix}/blog/topic/"))
        assert topic in index.links
        assert local in Page(Path("dist") / topic.lstrip("/") / "index.html").links
        assert item.findtext("title") == post.schema["headline"]
        assert item.findtext("description") == post.schema["description"]
        assert parsedate_to_datetime(item.findtext("pubDate")).date() == date.fromisoformat(
            post.schema["datePublished"]
        )
    print(f"{prefix}/blog/ verified {len(articles)} posts")


if __name__ == "__main__":
    check("", "/pt")
    check("/pt", "")
