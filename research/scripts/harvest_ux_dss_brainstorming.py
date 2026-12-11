import asyncio
import json
from pathlib import Path
import httpx
from harvest import fetch_openalex, fetch_arxiv, norm_title

UX_DSS_QUERIES = [
    # Visual Multi-Criteria Decision Support Systems (DSS) & Interactive Trade-Space UX
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "LineUp Visual Analysis of Multi-Attribute Rankings Gratzl Lex Gehlenborg", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "WeightLifter Visual Weight Space Exploration Multi-Criteria Decision Making Pajer", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "ValueCharts Analyzing Linear Models Expressing Preferences and Evaluations Carenini", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "Podium Ranking Data Using Mixed-Initiative Visual Analytics Wall", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "Critiquing-based recommenders survey Chen Pu", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "interactive visual analytics multi-criteria decision making trade space exploration", 10),

    # Visual Brainstorming, Group Ideation UX & Spatial Sensemaking
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "How the Group Affects the Mind A Cognitive Model of Idea Generation in Groups Nijstad Stroebe", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "Spatial Hypertext Designing for Change Marshall Shipman", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "brainstorming visual canvas ideation creativity support tools CHI UIST", 10),
    ("T11_UX_Visual_DSS_Brainstorming", "arxiv", "(abs:\"brainstorming\" OR abs:\"ideation\") AND (abs:\"canvas\" OR abs:\"spatial\" OR abs:\"visual\") AND abs:\"LLM\"", 12),
    ("T11_UX_Visual_DSS_Brainstorming", "arxiv", "abs:\"decision support\" AND (abs:\"visual\" OR abs:\"interactive\") AND (abs:\"trade-off\" OR abs:\"tradeoff\" OR abs:\"multi-criteria\")", 10),

    # Visual Uncertainty & Interactive Probability Elicitation UX
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "Hypothetical Outcome Plots Outperform Error Bars and Violin Plots Hullman", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "When ish is My Bus User-centered Visualizations of Uncertainty Quantile Dotplots Kay", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "MATCH A web-based tool for eliciting probability distributions Morris Oakley", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "openalex", "Uncertainty Displays Using Quantile Dotplots or CDFs Improve Transit Decision-Making Fernandes", 5),
    ("T11_UX_Visual_DSS_Brainstorming", "arxiv", "abs:\"uncertainty visualization\" AND abs:\"decision\" AND (abs:\"quantile\" OR abs:\"elicitation\" OR abs:\"interactive\")", 10),
]


async def main():
    cat_path = Path("research/papers_catalog.json")
    existing_list = json.loads(cat_path.read_text(encoding="utf-8"))
    papers = {norm_title(p["title"]): p for p in existing_list}

    sem = asyncio.Semaphore(5)
    headers = {"User-Agent": "ProspectorResearch/1.0 (mailto:johnurbanik@gmail.com)"}
    async with httpx.AsyncClient(headers=headers, follow_redirects=True) as client:
        async def run_q(track, src, q, lim):
            async with sem:
                await asyncio.sleep(0.25)
                if src == "openalex":
                    return await fetch_openalex(client, track, q, lim)
                return await fetch_arxiv(client, track, q, lim)

        results = await asyncio.gather(*(run_q(*q) for q in UX_DSS_QUERIES))

    added = 0
    for batch in results:
        for p in batch:
            nt = norm_title(p["title"])
            if len(nt) < 10:
                continue
            if nt not in papers:
                papers[nt] = p
                added += 1
            else:
                ex = papers[nt]
                if not ex["pdf_url"] and p["pdf_url"]:
                    ex["pdf_url"] = p["pdf_url"]
                if len(p["abstract"]) > len(ex["abstract"]):
                    ex["abstract"] = p["abstract"]
                if (p["cited_by_count"] or 0) > (ex["cited_by_count"] or 0):
                    ex["cited_by_count"] = p["cited_by_count"]

    catalog = list(papers.values())
    cat_path.write_text(json.dumps(catalog, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"Added {added} new UX/DSS/Brainstorming papers. Total unique papers in catalog: {len(catalog)}")


if __name__ == "__main__":
    asyncio.run(main())
