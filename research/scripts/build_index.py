import json
from pathlib import Path

catalog = json.loads(Path("research/papers_catalog.json").read_text(encoding="utf-8"))
full_texts = [p for p in catalog if p.get("local_text") and Path(p["local_text"]).exists()]
by_t = {}
for p in full_texts:
    by_t.setdefault(p["track"], []).append(p)

lines = [
    "# Prospector Research Corpus Index",
    "",
    f"- **Full-text extracted papers on disk (`research/pdfs/` + `research/texts/`):** {len(full_texts)}",
    f"- **Total cataloged papers with metadata & abstracts (`research/papers_catalog.json`):** {len(catalog)}",
    "- **Harvest & download scripts:** `research/scripts/`",
    "",
]
for t, items in sorted(by_t.items()):
    lines.append(f"## {t} ({len(items)} full-text papers)")
    lines.append("")
    for p in sorted(items, key=lambda x: (-(x.get("year") or 0), x.get("title", ""))):
        au = ", ".join((p.get("authors") or [])[:3])
        yr = p.get("year") or "n.d."
        chars = p.get("char_count") or 0
        lines.append(f"- **[{yr}] {p['title']}** — *{au}* (`{p['local_text']}`, {chars:,} chars)")
    lines.append("")

Path("research/CORPUS_INDEX.md").write_text("\n".join(lines), encoding="utf-8")
print("Wrote clean research/CORPUS_INDEX.md:", len(full_texts), "full-text papers")
