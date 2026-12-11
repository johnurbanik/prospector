import asyncio
import json
from pathlib import Path
import httpx
import pypdfium2 as pdfium

LANDMARKS = [
    ("T3_Sensemaking_Canvases_Formalization", "2023_suh_sensecape", "https://arxiv.org/pdf/2305.11483.pdf", "Sensecape: Enabling Multilevel Exploration and Sensemaking with Large Language Models"),
    ("T3_Sensemaking_Canvases_Formalization", "2024_suh_luminate", "https://arxiv.org/pdf/2310.15176.pdf", "Luminate: Structured Generation and Exploration of Design Space with Large Language Models"),
    ("T3_Sensemaking_Canvases_Formalization", "2023_jiang_graphologue", "https://arxiv.org/pdf/2305.11473.pdf", "Graphologue: Exploring Large Language Model Responses with Interactive Diagrams"),
    ("T1_LLM_Active_Elicitation", "2024_mu_clarifygpt", "https://arxiv.org/pdf/2310.10996.pdf", "ClarifyGPT: A Framework for Enhancing LLM-Based Code Generation via Requirements Clarification"),
    ("T10_Architecture_DSM_Hardware_Specs", "2018_ralph_sci_software_design", "https://arxiv.org/pdf/1703.00544.pdf", "The Sensemaking-Coevolution-Implementation Theory of Software Design"),
    ("T2_Probabilities_Calibration_Relative", "2005_garthwaite_eliciting_probability_distributions", "https://arxiv.org/pdf/0803.2716.pdf", "Statistical Methods for Eliciting Probability Distributions (or arXiv elicitation)"),
    ("T7_CSP_QuickXplain_Configuration", "2006_boutilier_minimax_regret_elicitation", "https://www.cs.toronto.edu/~cebly/Papers/cpelic_aij06.pdf", "Constraint-based optimization and utility elicitation using the minimax decision criterion"),
    ("T3_Sensemaking_Canvases_Formalization", "1999_shipman_formality_considered_harmful", "https://people.engr.tamu.edu/shipman/papers/cscw99.pdf", "Formality Considered Harmful: Experiences, Emerging Themes, and Directions"),
    ("T6_Morphological_Integrative_TOC", "2006_ritchey_morphological_analysis", "https://www.swemorph.com/pdf/gma.pdf", "General Morphological Analysis: A general method for non-quantified modelling"),
    ("T10_Architecture_DSM_Hardware_Specs", "1972_parnas_decomposing_systems_into_modules", "https://www.win.tue.nl/~wstomv/edu/2ip30/references/criteria_for_modularization.pdf", "On the Criteria To Be Used in Decomposing Systems into Modules"),
]

async def main():
    headers = {"User-Agent": "Mozilla/5.0"}
    async with httpx.AsyncClient(headers=headers, follow_redirects=True, verify=False) as client:
        for track, slug, url, title in LANDMARKS:
            try:
                r = await client.get(url, timeout=25)
                if r.status_code == 200 and r.content[:1024].lstrip().startswith(b"%PDF"):
                    doc = pdfium.PdfDocument(r.content)
                    txt = "\n\n--- PAGE ---\n\n".join(doc[i].get_textpage().get_text_range() for i in range(len(doc)))
                    if len(txt) > 2500:
                        Path(f"research/pdfs/{slug}.pdf").write_bytes(r.content)
                        Path(f"research/texts/{slug}.txt").write_text(txt, encoding="utf-8")
                        print(f"[OK] {slug} ({len(doc)}pp, {len(txt)} chars) -- {title[:65]}")
                    else:
                        print(f"[EMPTY] {slug}")
                else:
                    print(f"[MISS {r.status_code}] {slug} ({url})")
            except Exception as e:
                print(f"[ERR] {slug}: {e}")

asyncio.run(main())
