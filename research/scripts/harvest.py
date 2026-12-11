import asyncio
import json
import re
import xml.etree.ElementTree as ET
from pathlib import Path
import httpx

QUERIES = [
    # Track 1: Active Elicitation & Clarification with LLMs (2022-2026)
    ("T1_LLM_Active_Elicitation", "openalex", "generative active task elicitation language models", 8),
    ("T1_LLM_Active_Elicitation", "openalex", "active preference elicitation large language models Bayesian experimental design", 10),
    ("T1_LLM_Active_Elicitation", "openalex", "clarification questions large language models ambiguous user intent", 10),
    ("T1_LLM_Active_Elicitation", "arxiv", "all:\"active elicitation\" OR all:\"preference elicitation\" AND all:\"language models\"", 12),
    ("T1_LLM_Active_Elicitation", "arxiv", "ti:clarification OR ti:eliciting AND abs:\"language model\" AND (abs:\"information gain\" OR abs:\"ambiguous\" OR abs:\"specification\")", 10),

    # Track 2: Calibrated vs Relative Probabilities, Credal Sets & Probability Elicitation
    ("T2_Probabilities_Calibration_Relative", "openalex", "statistical methods for eliciting probability distributions Garthwaite Kadane O'Hagan", 5),
    ("T2_Probabilities_Calibration_Relative", "openalex", "lay understanding of probability distributions Goldstein Rothschild", 5),
    ("T2_Probabilities_Calibration_Relative", "openalex", "comparative probability qualitative probability Walley imprecise probabilities", 8),
    ("T2_Probabilities_Calibration_Relative", "openalex", "verbal versus numerical probabilities decision making Wallsten Budescu", 6),
    ("T2_Probabilities_Calibration_Relative", "openalex", "ordinal conditional functions ranking functions Spohn belief revision", 5),
    ("T2_Probabilities_Calibration_Relative", "arxiv", "ti:calibration AND abs:\"language models\" AND (abs:\"verbalized\" OR abs:\"pairwise\" OR abs:\"comparative\")", 8),

    # Track 3: Progressive Formalization, Spatial Sensemaking & AI Canvases (Post-Miro)
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Formality Considered Harmful Shipman Marshall interactive systems", 5),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Sensecape multilevel exploration sensemaking large language models", 6),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Graphologue exploring large language model responses interactive diagrams", 6),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Luminate structured generation exploration design space large language models", 6),
    ("T3_Sensemaking_Canvases_Formalization", "arxiv", "(ti:sensemaking OR ti:canvas OR ti:brainstorming OR ti:ideation) AND abs:\"large language model\" AND (abs:\"diagram\" OR abs:\"spatial\" OR abs:\"design space\")", 12),

    # Track 4: Argument Mapping, IBIS, Wicked Problems & Presentation/Narrative Planning
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "Dilemmas in a General Theory of Planning Rittel Webber wicked problems", 4),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "gIBIS hypertext tool exploratory policy discussion Conklin Begeman", 5),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "acceptability of arguments calculus opposition Dung argumentation", 4),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "defeasible reasoning Pollock undercutting rebutting defeaters", 5),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "argument mapping critical thinking van Gelder deliberation", 6),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "presentation slide generation narrative structure storytelling HCI", 8),

    # Track 5: Decision Theory, Value-Focused Thinking, DSS & Rational Choice
    ("T5_Decision_Theory_VFT_DSS", "openalex", "Value-Focused Thinking Keeney creating decision opportunities", 6),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "behavioral model of rational choice Herbert Simon satisficing", 5),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "decision analysis influence diagrams Ronald Howard", 5),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "outranking methods multicriteria decision aid Bernard Roy ELECTRE", 5),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "cognitive biases decision support systems debiasing Arnott", 6),

    # Track 6: Morphological Analysis, Integrative Thinking & Conflict Resolution
    ("T6_Morphological_Integrative_TOC", "openalex", "General Morphological Analysis wicked problems Tom Ritchey cross-consistency", 8),
    ("T6_Morphological_Integrative_TOC", "openalex", "morphological matrix conceptual design engineering configuration selection", 8),
    ("T6_Morphological_Integrative_TOC", "openalex", "integrative thinking opposable mind Roger Martin strategic decision", 5),
    ("T6_Morphological_Integrative_TOC", "openalex", "Evaporating Cloud Theory of Constraints conflict resolution Goldratt", 6),

    # Track 7: Constraint Satisfaction, QuickXplain & Interactive Configuration
    ("T7_CSP_QuickXplain_Configuration", "openalex", "QuickXplain preferred explanations relaxations over-constrained problems Junker", 5),
    ("T7_CSP_QuickXplain_Configuration", "openalex", "minimal unsatisfiable subset conflict explanation interactive configuration Felfernig", 8),
    ("T7_CSP_QuickXplain_Configuration", "openalex", "valued constraint satisfaction soft constraints preference elicitation Rossi", 7),

    # Track 8: Backward Planning, Automated Planning, Critical Path & STNUs
    ("T8_Backward_Planning_STNU_CPM", "openalex", "backward planning forward planning goal pursuit psychological distance Park", 6),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "dynamic controllability simple temporal networks with uncertainty Morris Vidal", 7),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "hierarchical task network planning HTN Erol Hendler Nau", 5),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "prospective hindsight project premortem Gary Klein overconfidence", 6),

    # Track 9: Cognitive Task Analysis & Personal Introspection / Self-Knowledge
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Critical Decision Method eliciting knowledge Gary Klein Calderwood", 5),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Applied Cognitive Task Analysis Militello Hutton", 5),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Self-Knowledge limits value potential improvement Timothy Wilson Dunn", 5),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "telling more than we can know verbal reports mental processes Nisbett Wilson", 4),
    ("T9_CTA_Introspection_SelfKnowledge", "arxiv", "(ti:introspection OR ti:\"reflective equilibrium\" OR ti:\"value alignment\" OR ti:\"personal values\") AND abs:\"language model\" AND abs:\"elicitation\"", 8),

    # Track 10: Software/Systems Architecture, DSMs, Vision & Hardware Tradespace
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "criteria to be used in decomposing systems into modules Parnas", 4),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "software architecture as a set of architectural design decisions Jansen Bosch", 6),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "Design Structure Matrix methods applications Eppinger Browning Steward", 8),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "Multi-Attribute Tradespace Exploration Ross Hastings systems architecting", 6),
    ("T10_Architecture_DSM_Hardware_Specs", "arxiv", "(ti:specification OR ti:\"spec-driven\" OR ti:requirements) AND abs:\"coding agent\" OR (abs:\"software architecture\" AND abs:\"decision\" AND abs:\"LLM\")", 10),
]

def reconstruct_abstract(inv):
    if not inv:
        return ""
    words = {}
    for w, positions in inv.items():
        for p in positions:
            words[p] = w
    if not words:
        return ""
    return " ".join(words[i] for i in sorted(words.keys()))

def norm_title(t):
    return re.sub(r"[^a-z0-9]+", "", (t or "").lower())

async def fetch_openalex(client, track, query, limit):
    url = "https://api.openalex.org/works"
    params = {"search": query, "per-page": limit}
    for attempt in range(3):
        try:
            r = await client.get(url, params=params, timeout=25)
            if r.status_code == 200:
                data = r.json()
                out = []
                for w in data.get("results", []):
                    title = w.get("title") or ""
                    if not title:
                        continue
                    authors = [a.get("author", {}).get("display_name", "") for a in w.get("authorships", [])[:6]]
                    oa_url = (w.get("open_access") or {}).get("oa_url") or ""
                    pdf_url = ((w.get("best_oa_location") or {}).get("pdf_url")) or oa_url
                    venue = (((w.get("primary_location") or {}).get("source") or {}).get("display_name")) or ""
                    out.append({
                        "track": track,
                        "source": "openalex",
                        "id": w.get("id", ""),
                        "doi": w.get("doi") or "",
                        "title": title.strip(),
                        "year": w.get("publication_year"),
                        "authors": [a for a in authors if a],
                        "venue": venue,
                        "cited_by_count": w.get("cited_by_count", 0),
                        "pdf_url": pdf_url or "",
                        "abstract": reconstruct_abstract(w.get("abstract_inverted_index")),
                        "query": query,
                    })
                return out
            elif r.status_code == 429:
                await asyncio.sleep(1.5 * (attempt + 1))
        except Exception as e:
            await asyncio.sleep(1)
    return []

async def fetch_arxiv(client, track, query, limit):
    url = "https://export.arxiv.org/api/query"
    params = {"search_query": query, "start": 0, "max_results": limit, "sortBy": "relevance"}
    for attempt in range(3):
        try:
            r = await client.get(url, params=params, timeout=25)
            if r.status_code == 200:
                root = ET.fromstring(r.text)
                ns = {"a": "http://www.w3.org/2005/Atom"}
                out = []
                for entry in root.findall("a:entry", ns):
                    title = (entry.findtext("a:title", "", ns) or "").replace("\n", " ").strip()
                    title = re.sub(r"\s+", " ", title)
                    summary = (entry.findtext("a:summary", "", ns) or "").replace("\n", " ").strip()
                    summary = re.sub(r"\s+", " ", summary)
                    aid = (entry.findtext("a:id", "", ns) or "").strip()
                    pub = (entry.findtext("a:published", "", ns) or "")[:4]
                    authors = [au.findtext("a:name", "", ns) for au in entry.findall("a:author", ns)[:6]]
                    pdf_url = ""
                    for link in entry.findall("a:link", ns):
                        if link.attrib.get("title") == "pdf" or link.attrib.get("type") == "application/pdf":
                            pdf_url = link.attrib.get("href", "")
                    if not pdf_url and "arxiv.org/abs/" in aid:
                        pdf_url = aid.replace("/abs/", "/pdf/") + ".pdf"
                    out.append({
                        "track": track,
                        "source": "arxiv",
                        "id": aid,
                        "doi": "",
                        "title": title,
                        "year": int(pub) if pub.isdigit() else None,
                        "authors": authors,
                        "venue": "arXiv",
                        "cited_by_count": 0,
                        "pdf_url": pdf_url,
                        "abstract": summary,
                        "query": query,
                    })
                return out
        except Exception:
            await asyncio.sleep(1)
    return []

async def main():
    sem = asyncio.Semaphore(5)
    headers = {"User-Agent": "ProspectorResearch/1.0 (mailto:johnurbanik@gmail.com)"}
    async with httpx.AsyncClient(headers=headers, follow_redirects=True) as client:
        async def run_q(track, src, q, lim):
            async with sem:
                await asyncio.sleep(0.25)
                if src == "openalex":
                    return await fetch_openalex(client, track, q, lim)
                else:
                    return await fetch_arxiv(client, track, q, lim)

        results = await asyncio.gather(*(run_q(*q) for q in QUERIES))

    papers = {}
    # Seed Simon 1962 explicitly
    papers[norm_title("The Architecture of Complexity")] = {
        "track": "T10_Architecture_DSM_Hardware_Specs",
        "source": "direct_pdf",
        "id": "https://faculty.sites.iastate.edu/tesfatsi/archive/tesfatsi/ArchitectureOfComplexity.HSimon1962.pdf",
        "doi": "10.2307/985254",
        "title": "The Architecture of Complexity",
        "year": 1962,
        "authors": ["Herbert A. Simon"],
        "venue": "Proceedings of the American Philosophical Society",
        "cited_by_count": 15000,
        "pdf_url": "https://faculty.sites.iastate.edu/tesfatsi/archive/tesfatsi/ArchitectureOfComplexity.HSimon1962.pdf",
        "abstract": "Examines hierarchy, stable intermediate forms, near-decomposability, and state vs. process descriptions across physical, biological, social, and symbolic complex systems.",
        "query": "seed",
        "local_text": "research/texts/simon_1962_architecture_of_complexity.txt"
    }

    for batch in results:
        for p in batch:
            nt = norm_title(p["title"])
            if len(nt) < 10:
                continue
            if nt not in papers:
                papers[nt] = p
            else:
                # Merge pdf_url or abstract or higher citation count if missing
                existing = papers[nt]
                if not existing["pdf_url"] and p["pdf_url"]:
                    existing["pdf_url"] = p["pdf_url"]
                if len(p["abstract"]) > len(existing["abstract"]):
                    existing["abstract"] = p["abstract"]
                if (p["cited_by_count"] or 0) > (existing["cited_by_count"] or 0):
                    existing["cited_by_count"] = p["cited_by_count"]

    catalog = list(papers.values())
    Path("research/papers_catalog.json").write_text(json.dumps(catalog, indent=2, ensure_ascii=False), encoding="utf-8")

    by_track = {}
    with_abs = 0
    with_pdf = 0
    for p in catalog:
        by_track.setdefault(p["track"], []).append(p)
        if p["abstract"]:
            with_abs += 1
        if p["pdf_url"]:
            with_pdf += 1

    print(f"Total unique papers harvested: {len(catalog)} (with abstract: {with_abs}, with OA/PDF link: {with_pdf})")
    for t, items in sorted(by_track.items()):
        pdfs = sum(1 for x in items if x["pdf_url"])
        print(f"  {t}: {len(items)} papers ({pdfs} with PDF/OA URL)")

if __name__ == "__main__":
    asyncio.run(main())
