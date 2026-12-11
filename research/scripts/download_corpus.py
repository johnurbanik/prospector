import asyncio
import json
import re
from pathlib import Path
import httpx
import pypdfium2 as pdfium

RELEVANCE_KEYWORDS = [
    "elicitation", "elicit", "preference", "probability", "probabilities", "calibration",
    "calibrated", "verbal", "imprecise", "credal", "comparative", "pairwise",
    "clarification", "ambiguous", "information gain", "experimental design",
    "sensemaking", "formality", "diagram", "canvas", "whiteboard", "brainstorming",
    "design space", "argument", "argumentation", "ibis", "wicked", "defeasible",
    "slide", "presentation", "narrative", "storytelling",
    "decision", "value-focused", "satisficing", "bounded rationality", "outranking",
    "debiasing", "influence diagram", "multicriteria",
    "morphological", "integrative thinking", "theory of constraints", "evaporating cloud",
    "set-based", "paradox",
    "constraint", "quickxplain", "over-constrained", "unsatisfiable", "configuration",
    "minimax regret", "soft constraint",
    "backward planning", "forward planning", "temporal network", "controllability",
    "critical path", "critical chain", "htn", "hierarchical task", "causal link",
    "premortem", "prospective hindsight", "schedule risk",
    "cognitive task analysis", "critical decision method", "self-knowledge", "introspection",
    "strong inference", "choice blindness",
    "architecture", "decomposing", "modules", "design structure matrix", "tradespace",
    "atam", "coevolution", "design decisions", "complexity"
]

EXCLUDE_KEYWORDS = [
    "fisheries", "volcanic", "automobile engine rubber", "respect, self-respect",
    "legal duty to tell the truth", "memory technologies: metaphysics", "public organizations"
]

def score_paper(p):
    text = ((p.get("title") or "") * 3 + " " + (p.get("abstract") or "")).lower()
    for bad in EXCLUDE_KEYWORDS:
        if bad in text:
            return -100
    hits = sum(2 if kw in (p.get("title") or "").lower() else 1 for kw in RELEVANCE_KEYWORDS if kw in text)
    cites_bonus = min(8, int((p.get("cited_by_count") or 0) ** 0.25))
    arxiv_bonus = 3 if "arxiv.org" in (p.get("pdf_url") or "") else 0
    pdf_bonus = 2 if (p.get("pdf_url") or "").endswith(".pdf") else 0
    return hits + cites_bonus + arxiv_bonus + pdf_bonus

def slugify(p):
    yr = p.get("year") or "nd"
    au = (p.get("authors") or ["anon"])[0].split()[-1].lower()
    au = re.sub(r"[^a-z0-9]", "", au) or "anon"
    ti = re.sub(r"[^a-z0-9]+", "_", (p.get("title") or "").lower()).strip("_")[:55]
    return f"{yr}_{au}_{ti}"

async def try_download_one(client, p, sem):
    if p.get("local_text") and Path(p["local_text"]).exists():
        txt = Path(p["local_text"]).read_text(encoding="utf-8", errors="ignore")
        p["char_count"] = len(txt)
        return True

    urls = []
    u = p.get("pdf_url") or ""
    if "arxiv.org/abs/" in u:
        u = u.replace("/abs/", "/pdf/")
    if "arxiv.org/pdf/" in u and not u.endswith(".pdf"):
        u = u + ".pdf"
    if u:
        urls.append(u)
    aid = p.get("id") or ""
    if "arxiv.org/abs/" in aid:
        au = aid.replace("/abs/", "/pdf/") + ".pdf"
        if au not in urls:
            urls.append(au)

    if not urls:
        return False

    slug = slugify(p)
    pdf_path = Path("research/pdfs") / f"{slug}.pdf"
    txt_path = Path("research/texts") / f"{slug}.txt"

    async with sem:
        for target_url in urls:
            try:
                r = await client.get(target_url, timeout=25)
                if r.status_code != 200 or len(r.content) < 10000:
                    continue
                if not r.content[:1024].lstrip().startswith(b"%PDF"):
                    continue
                doc = pdfium.PdfDocument(r.content)
                n_pages = len(doc)
                if n_pages < 2 or n_pages > 120:
                    continue
                pages_txt = []
                for i in range(n_pages):
                    pages_txt.append(doc[i].get_textpage().get_text_range())
                full_txt = "\n\n--- PAGE ---\n\n".join(pages_txt)
                if len(full_txt.strip()) < 2500:
                    continue
                pdf_path.write_bytes(r.content)
                txt_path.write_text(full_txt, encoding="utf-8")
                p["local_pdf"] = str(pdf_path).replace("\\", "/")
                p["local_text"] = str(txt_path).replace("\\", "/")
                p["page_count"] = n_pages
                p["char_count"] = len(full_txt)
                return True
            except Exception:
                continue
    return False

async def main():
    cat_path = Path("research/papers_catalog.json")
    catalog = json.loads(cat_path.read_text(encoding="utf-8"))

    by_track = {}
    for p in catalog:
        p["_score"] = score_paper(p)
        if p["_score"] > 0 and (p.get("pdf_url") or p.get("local_text")):
            by_track.setdefault(p["track"], []).append(p)

    # Pick top 24 candidates per track (up to ~240 attempts) so at least 110-150 cleanly download as full PDFs
    candidates = []
    for t, items in sorted(by_track.items()):
        items.sort(key=lambda x: -x["_score"])
        candidates.extend(items[:24])

    print(f"Attempting full-text PDF download & extraction on {len(candidates)} top-ranked candidates across {len(by_track)} tracks...")
    sem = asyncio.Semaphore(10)
    headers = {
        "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) ProspectorAcademicHarvester/1.0 (mailto:johnurbanik@gmail.com)",
        "Accept": "application/pdf,*/*"
    }
    async with httpx.AsyncClient(headers=headers, follow_redirects=True, verify=False) as client:
        outcomes = await asyncio.gather(*(try_download_one(client, p, sem) for p in candidates))

    cat_path.write_text(json.dumps(catalog, indent=2, ensure_ascii=False), encoding="utf-8")

    downloaded = [p for p in catalog if p.get("local_text") and Path(p["local_text"]).exists()]
    print(f"\nSUCCESSFULLY DOWNLOADED & EXTRACTED FULL-TEXT PAPERS: {len(downloaded)}")
    dl_by_track = {}
    for p in downloaded:
        dl_by_track.setdefault(p["track"], []).append(p)
    for t, items in sorted(dl_by_track.items()):
        print(f"  {t}: {len(items)} full-text PDFs extracted")

if __name__ == "__main__":
    asyncio.run(main())
