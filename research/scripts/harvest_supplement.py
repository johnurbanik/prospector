import asyncio
import json
import re
import xml.etree.ElementTree as ET
from pathlib import Path
import httpx
from harvest import fetch_openalex, fetch_arxiv, norm_title

SUPP_QUERIES = [
    # Exact LLM Active Elicitation breakthroughs
    ("T1_LLM_Active_Elicitation", "arxiv", "ti:\"Eliciting Human Preferences with Language Models\"", 5),
    ("T1_LLM_Active_Elicitation", "arxiv", "ti:\"Active Preference Elicitation\" OR ti:\"Bayesian Experimental Design\" AND abs:\"language model\"", 10),
    ("T1_LLM_Active_Elicitation", "arxiv", "abs:\"active elicitation\" AND abs:\"expected information gain\" AND abs:\"LLM\"", 8),

    # Calibrated vs Relative / Pairwise Probability & LLM Calibration
    ("T2_Probabilities_Calibration_Relative", "openalex", "Lay understanding of probability distributions Goldstein Rothschild", 4),
    ("T2_Probabilities_Calibration_Relative", "openalex", "Walley Statistical Reasoning with Imprecise Probabilities credal", 5),
    ("T2_Probabilities_Calibration_Relative", "arxiv", "abs:\"pairwise comparison\" AND abs:\"verbalized\" AND abs:\"calibration\" AND abs:\"language models\"", 8),

    # Team Brainstorming, Miro/Whiteboard Alternatives, Progressive Formalization
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Formality Considered Harmful Experiences Emerging Themes Shipman Marshall", 4),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Idea Generation and the Quality of the Best Idea Girotra Terwiesch Ulrich", 4),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Productivity loss in brainstorming groups Diehl Stroebe", 4),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "Graphologue Exploring Large Language Model Responses Interactive Diagrams", 4),
    ("T3_Sensemaking_Canvases_Formalization", "openalex", "digital whiteboard collaborative sensemaking affinity diagramming CHI CSCW", 8),

    # Presentation Decks, Assertion-Evidence, & Argument Mapping
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "Rethinking the Design of Presentation Slides Assertion-Evidence Alley", 5),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "Dilemmas in a general theory of planning Rittel Webber", 3),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "On the acceptability of arguments Dung 1995", 3),
    ("T4_Argument_Mapping_IBIS_Decks", "openalex", "Enhancing critical thinking skills argument mapping van Gelder", 5),
    ("T4_Argument_Mapping_IBIS_Decks", "arxiv", "(ti:slide OR ti:presentation OR ti:deck) AND abs:\"narrative\" AND abs:\"language model\"", 8),

    # Value-Focused Thinking, Decision Theory, Rational Choice
    ("T5_Decision_Theory_VFT_DSS", "openalex", "Value-focused thinking Identifying decision opportunities Keeney", 5),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "A Behavioral Model of Rational Choice Simon 1955", 3),
    ("T5_Decision_Theory_VFT_DSS", "openalex", "Decision Analysis Practice and Promise Ronald Howard", 4),

    # Morphological Analysis, Integrative Thinking, Set-Based Concurrent Engineering (Hardware!)
    ("T6_Morphological_Integrative_TOC", "openalex", "Problem structuring using computer-aided morphological analysis Ritchey", 5),
    ("T6_Morphological_Integrative_TOC", "openalex", "Second Toyota Paradox delaying decisions Set-Based Concurrent Engineering Ward Sobek", 6),
    ("T6_Morphological_Integrative_TOC", "openalex", "Paradox mindset integrative thinking Miron-Spektor Roger Martin", 6),

    # QuickXplain & Constraint Satisfaction
    ("T7_CSP_QuickXplain_Configuration", "openalex", "QUICKXPLAIN Preferred Explanations and Relaxations Junker", 4),

    # Backward Planning, CPM, Critical Chain, Automated Planning (POCL)
    ("T8_Backward_Planning_STNU_CPM", "openalex", "Relative Effects of Forward and Backward Planning on Goal Pursuit Park Lu Hedgcock", 4),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "Critical-Path Planning and Scheduling Kelley Walker", 4),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "merits and pitfalls of critical chain scheduling Herroelen Leus", 4),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "Modeling impacts of process architecture on cost and schedule risk Browning Eppinger", 5),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "Systematic Nonlinear Planning McAllester Rosenblitt causal link", 4),
    ("T8_Backward_Planning_STNU_CPM", "openalex", "Imagining a bad outcome prospective hindsight Mitchell Russo Pennington", 4),

    # Cognitive Task Analysis, Strong Inference (Research), & Introspection
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Critical decision method for eliciting knowledge Klein Calderwood MacGregor", 4),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Strong Inference John R. Platt 1964", 4),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Telling more than we can know Nisbett Wilson 1977", 3),
    ("T9_CTA_Introspection_SelfKnowledge", "openalex", "Self-Knowledge Its Limits Value Potential Wilson Dunn", 4),

    # How Software Architects Work, Set Visions, & Evaluate Tradeoffs
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "The 4+1 View Model of Architecture Kruchten", 4),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "ATAM Method for Architecture Evaluation Kazman Klein Clements", 5),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "Sensemaking-Coevolution-Implementation Theory of Software Design Paul Ralph", 5),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "How do software architects make decisions Tang van Vliet", 6),
    ("T10_Architecture_DSM_Hardware_Specs", "openalex", "Design Structure Matrix Methods and Applications Eppinger Browning", 4),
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
                else:
                    return await fetch_arxiv(client, track, q, lim)
        results = await asyncio.gather(*(run_q(*q) for q in SUPP_QUERIES))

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
    print(f"Added {added} new papers. Total unique papers in catalog: {len(catalog)}")

if __name__ == "__main__":
    asyncio.run(main())
