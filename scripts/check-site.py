"""Check the assembled documentation site, including generated downloads and search destinations."""

import argparse
import json
import os
import sys
import tomllib
from html.parser import HTMLParser
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]


class PageLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.canonical = []
        self.markdown = []
        self.links = set()
        self.hreflang = {}

    def handle_starttag(self, tag, attributes):
        attrs = dict(attributes)
        href = attrs.get("href")
        if tag == "a" and href:
            self.links.add(href)
        if tag == "link" and attrs.get("rel") == "canonical":
            self.canonical.append(href)
        if (
            tag == "link"
            and attrs.get("rel") == "alternate"
            and attrs.get("type") == "text/markdown"
        ):
            self.markdown.append(href)
        if tag == "link" and attrs.get("rel") == "alternate" and attrs.get("hreflang"):
            self.hreflang[attrs["hreflang"]] = href


def same_urls(label, expected, actual):
    if expected != actual:
        examples = sorted(expected ^ actual)[:3]
        raise ValueError(
            f"{label} differs from the rendered pages: {', '.join(examples)}"
        )


def check(public):
    site = ROOT / "site"
    base = (
        (os.environ.get("TELCO_SITE_BASE_URL") or tomllib.loads((site / "config.toml").read_text())["base_url"]).rstrip("/") + "/"
    )
    guides = {
        p.stem for p in (site / "content/docs").glob("*.md") if p.name != "_index.md"
    }
    urls = set()
    alternates = {}
    directory_links = set()
    manifest = (public / "llms.txt").read_text().splitlines()

    for page in public.rglob("index.html"):
        path = page.relative_to(public).as_posix().removesuffix("index.html")
        url = base + path
        links = PageLinks()
        links.feed(page.read_text())
        if links.canonical != [url]:
            raise ValueError(f"{path}index.html: expected canonical {url}")
        urls.add(url)
        if links.hreflang:
            alternates[url] = links.hreflang
        if path == "docs/":
            directory_links = links.links
        if path.startswith("docs/") and path != "docs/":
            twin = path.rstrip("/") + ".md"
            if links.markdown != [base + twin] or not (public / twin).is_file():
                raise ValueError(f"{twin}: missing or incorrect Markdown alternate")
            if not any(f"]({twin})" in line for line in manifest):
                raise ValueError(f"llms.txt: missing {twin}")

    guide_urls = {f"{base}docs/{slug}/" for slug in guides}
    missing = guide_urls - directory_links
    if missing:
        raise ValueError(f"Guide directory is missing {min(missing)}")
    docs_url = base + "docs/"
    same_urls(
        "Rendered guides",
        guide_urls,
        {url for url in urls if url.startswith(docs_url) and url != docs_url},
    )
    sitemap = ElementTree.parse(public / "sitemap.xml")
    same_urls("Sitemap", urls, {entry.text for entry in sitemap.iterfind(".//{*}loc")})

    index = (public / "search_index.en.js").read_text().strip()
    docs = json.loads(index.removeprefix("window.searchIndex = ").removesuffix(";"))[
        "documentStore"
    ]["docs"]
    german = {url for url in urls if url.startswith(base + "de/")}
    if base + "de/" not in german:
        raise ValueError("The German home page is missing")
    for url in german:
        pair = alternates.get(url, {})
        english = pair.get("en")
        if pair.get("de") != url or english not in urls or pair.get("x-default") != english:
            raise ValueError(f"{url}: missing hreflang alternates")
        if alternates.get(english, {}).get("de") != url:
            raise ValueError(f"{english}: missing hreflang to {url}")
    same_urls("Search index", urls - german, set(docs))
    for url, doc in docs.items():
        if doc["id"] != url:
            raise ValueError(f"Search document ID differs from its URL: {url}")

    assets = [
        (path, public / path.relative_to(ROOT))
        for path in (ROOT / "schemas/events/v1").glob("*.json")
    ]
    for name in ("review.json", "tariffs.json"):
        assets.append((ROOT / "samples/assurance" / name, public / "examples/assurance" / name))
    assets.append((site / "static/examples/assurance/report.html", public / "examples/assurance/report.html"))
    assets.append((ROOT / "deploy/datev.example.json", public / "examples/datev.example.json"))
    for name in ("registry.json", "crm.json", "portal.json"):
        assets.append((ROOT / "samples/complaints" / name, public / "examples/complaints" / name))
    for name in ("snapshot.json", "sender.json"):
        assets.append((ROOT / "samples/dispatch" / name, public / "examples/dispatch" / name))
    for name in ("register.json", "receipt.json", "imported.json", "EXTF_example.csv"):
        assets.append((ROOT / "samples/finance" / name, public / "examples/finance" / name))
    assets.append((ROOT / "deploy/operator.example.toml", public / "examples/operator.example.toml"))
    for name in ("package", "register", "report", "control"):
        assets.append((ROOT / f"samples/migration/{name}.json", public / f"examples/migration-{name}.json"))
    assets.append((ROOT / "schemas/asyncapi.json", public / "schemas/asyncapi.json"))
    for domain in ("bill", "accounting", "contract", "usage", "portal", "agent"):
        assets.append(
            (ROOT / f"services/{domain}d/openapi.yaml", public / f"schemas/{domain}.openapi.yaml")
        )
    assets.append(
        (site / "static/playground/telco.wasm", public / "playground/telco.wasm")
    )
    for source, built in assets:
        if source.read_bytes() != built.read_bytes():
            raise ValueError(f"{built.relative_to(public)} differs from its source")

    print(
        f"Publication verified: {len(urls)} indexed pages, {len(guides)} Markdown guides, {len(assets)} downloadable assets."
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("public", nargs="?", type=Path, default=ROOT / "target/site")
    try:
        check(parser.parse_args().public)
    except (OSError, ValueError, KeyError, ElementTree.ParseError) as error:
        sys.exit(f"Site check failed: {error}")
