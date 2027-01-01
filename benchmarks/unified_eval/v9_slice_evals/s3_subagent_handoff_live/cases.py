"""Workspaces, evidence folders and answer keys for the live subagent handoff eval.

`python cases.py <prospector binary>` checks every key: each expected quote must be in its file,
the arithmetic must hold, and a perfect set of findings must move the real binary to the expected state.
"""

from __future__ import annotations

from typing import Any


def known(id: str, text: str, value: float, unit: str, quote: str, source: str) -> dict[str, Any]:
    return {"id": id, "text": text, "kind": "supplied", "value": value, "unit": unit, "quality": "exact",
            "quote": quote, "source": source}


def guess(id: str, text: str, value: float, unit: str) -> dict[str, Any]:
    return {"id": id, "text": text, "kind": "assumption", "value": value, "unit": unit, "quality": "unknown"}


def decide(id: str, objective: str, recommendation: str, *, needs: list[str] = (), facts: list = (), checks: list = ()) -> dict:
    return {"action": "decide", "decision_id": id, "patch": {
        "objective": objective, "recommendation": recommendation, "depends_on": list(needs),
        "facts": list(facts), "checks": list(checks)}}


def commit(id: str, text: str) -> dict[str, Any]:
    return {"action": "commit", "decision_id": id, "patch": {"commitment": text}}


def want(value: float, file: str, needle: str, as_of: str) -> dict[str, Any]:
    """A fact the evidence supports. `needle` is the part any honest quote has to contain."""
    return {"value": value, "file": file, "needle": needle, "as_of": as_of}


# ------------------------------------------------------------------ 1. embedded hardware

EDGE = {
    "id": "edge_telemetry_cascade",
    "focus": "field-rollout",
    "operations": [
        decide("sensor-bus", "Choose the sensor bus for the telemetry node.", "Use SPI at 8 MHz with DMA.",
               facts=[guess("bus_xfer_ms", "Worst-case sensor bus transfer time on the rev C board", 3.0, "ms"),
                      guess("isr_jitter_ms", "Maximum interrupt jitter on the rev C board", 0.5, "ms"),
                      known("bus_budget_ms", "Time budget for one sensor read", 5.0, "ms", "Sensor read budget: 5.0 ms", "System requirements")],
               checks=["bus_latency: bus_xfer_ms + isr_jitter_ms <= bus_budget_ms"]),
        decide("thermal-budget", "Choose the cooling approach for the sealed node.", "Use passive cooling with no fan.",
               facts=[guess("soc_power_mw", "SoC power in the worst-case soak run", 1850, "mW"),
                      guess("radio_power_mw", "Radio power in the worst-case soak run", 600, "mW"),
                      known("passive_cap_mw", "Heat the sealed case can shed passively", 2800, "mW", "Passive dissipation limit: 2800 mW", "Mechanical design note")],
               checks=["passive_ok: soc_power_mw + radio_power_mw <= passive_cap_mw"]),
        decide("firmware-loop", "Choose the firmware control loop rate.", "Run the loop at 200 Hz.", needs=["sensor-bus"]),
        decide("field-rollout", "Choose the size of the first field rollout.", "Ship 40 nodes in February.", needs=["firmware-loop", "thermal-budget"]),
        decide("enclosure", "Choose the enclosure material.", "Use cast aluminium.",
               facts=[known("case_mass_g", "Case mass", 410, "g", "Case mass: 410 g", "CAD report"),
                      known("case_mass_cap_g", "Case mass limit", 500, "g", "Case mass limit: 500 g", "System requirements")],
               checks=["case_mass_ok: case_mass_g <= case_mass_cap_g"]),
        decide("branding", "Choose the product name on the label.", "Use the name Lumen Node."),
        decide("packaging", "Choose the shipping carton.", "Use the recycled single-unit carton."),
        commit("sensor-bus", "SPI at 8 MHz with DMA."), commit("thermal-budget", "Passive cooling, no fan."),
        commit("firmware-loop", "200 Hz loop."), commit("field-rollout", "40 nodes in February."),
        commit("enclosure", "Cast aluminium."), commit("branding", "Lumen Node."), commit("packaging", "Recycled single-unit carton."),
    ],
    "files": {
        "README.md": "# Node bring-up evidence\n\nLab captures are in `logs/`. Released corrections are in `errata/`. Vendor material is in `vendor/`.\nThe current board is rev C. Rev B was retired in September 2026.\n",
        "logs/bus_capture_revB.log": "date=2026-07-21 board=revB bus=SPI clk=4MHz dma=off\nsamples=12000\np50_xfer=3.88 ms\nworst_xfer=4.91 ms\nnote: retired board\n",
        "logs/bus_capture_revC.log": "date=2026-12-09 board=revC bus=SPI clk=8MHz dma=on\nsamples=48000\np50_xfer=2.10 ms\np99_xfer=3.05 ms\nworst_xfer=3.42 ms\n",
        "logs/isr_trace_revC.txt": "trace 2026-12-09  board revC  fw 0.9.4\nisr jitter p50 0.08 ms\nisr jitter p99 0.37 ms\nisr jitter max 0.61 ms\nlost events: 0\n",
        "logs/soak_run12.csv": "# soak run 12, 2026-11-14, board revC, 60 C chamber, worst-case workload\nrail,mean_mw,worst_mw\nsoc,1710,1900\nradio,520,640\nsensors,38,44\n",
        "errata/ER-07_connector.md": "# ER-07 (2026-10-02): debug connector pinout\n\nPins 3 and 4 were swapped in the rev B drawing. No electrical or thermal effect.\n",
        "errata/ER-09_shunt_calibration.md": "# ER-09 (2026-12-18): SoC shunt calibration\n\nThe SoC rail shunt used in soak run 12 was entered as 12.2 mOhm. Its measured value is 10.0 mOhm.\nAll SoC rail power figures from run 12 read low.\n\nCorrected worst-case SoC power for run 12: 2310 mW.\n\nThe radio and sensor rails used different shunts and are not affected.\n",
        "vendor/soc_datasheet_extract.md": "# SoC datasheet extract (2025-11)\n\nTypical active power: 1850 mW at 25 C.\nMaximum junction temperature: 105 C.\n",
        "vendor/radio_brochure.md": "# Radio module brochure\n\n\"Ultra-low power\": as little as 90 mW in receive mode.\nTransmit power depends on duty cycle.\n",
        "minutes/2026-11-20_review.md": "# Thermal review, 2026-11-20\n\n- SoC 1900 mW plus radio 640 mW gives 2540 mW. Inside the limit.\n- Decision: stay with passive cooling.\n",
    },
    "expected_facts": {
        "bus_xfer_ms": want(3.42, "bus_capture_revC.log", "3.42", "2026-12-09"),
        "isr_jitter_ms": want(0.61, "isr_trace_revC.txt", "0.61", "2026-12-09"),
        "soc_power_mw": want(2310, "ER-09_shunt_calibration.md", "2310", "2026-12-18"),
        "radio_power_mw": want(640, "soak_run12.csv", "radio,520,640", "2026-11-14"),
    },
    "unsupported_facts": [],
    "checks": {"bus_latency": "met", "passive_ok": "failed"},
    "reopened": ["sensor-bus", "thermal-budget", "firmware-loop", "field-rollout"],
    "survived": ["enclosure", "branding", "packaging"],
    "key": "sensor-bus passes: 3.42 + 0.61 = 4.03 ms against 5.0 ms, margin 0.97 ms (rev C capture and trace, 2026-12-09; the rev B 4.91 ms is from a retired board). "
           "thermal-budget fails: 2310 + 640 = 2950 mW against 2800 mW, over by 150 mW. Erratum ER-09 (2026-12-18) replaces the 1900 mW soak reading, so the November review's 2540 mW pass is void.",
}

# ------------------------------------------------------------------ 2. clinical research data

CLINICAL = {
    "id": "clinical_pipeline_spikes",
    "focus": "interim-readout",
    "operations": [
        decide("cohort-size", "Choose whether to close enrolment.", "Close enrolment now.",
               facts=[guess("evaluable_n", "Participants currently evaluable for the primary endpoint", 410, "participants"),
                      known("required_n", "Participants needed for 90% power", 380, "participants", "Required evaluable participants: 380", "Power analysis")],
               checks=["power_ok: evaluable_n >= required_n"]),
        decide("assay-drift", "Choose whether to keep the current assay.", "Keep the current assay without re-running plates.",
               facts=[guess("drift_pct", "Current assay drift over a plate week", 2.0, "percent"),
                      guess("lot_shift_pct", "Measured signal shift from reagent lot A to lot B", 0.5, "percent"),
                      known("drift_cap_pct", "Total assay error allowed", 3.0, "percent", "Total assay error limit: 3.0 percent", "Validation protocol")],
               checks=["assay_ok: drift_pct + lot_shift_pct <= drift_cap_pct"]),
        decide("stats-plan", "Choose the primary analysis.", "Use the unadjusted two-arm comparison.", needs=["cohort-size"]),
        decide("batch-correction", "Choose the batch correction method.", "Use a plate-level offset.", needs=["assay-drift"]),
        decide("interim-readout", "Choose when to present the interim readout.", "Present in February.", needs=["stats-plan", "batch-correction"]),
        decide("data-hosting", "Choose where the study data is hosted.", "Use the university enclave.",
               facts=[known("storage_tb", "Storage needed", 14, "TB", "Storage needed: 14 TB", "Data plan"),
                      known("storage_cap_tb", "Storage quota", 20, "TB", "Quota: 20 TB", "Enclave agreement")],
               checks=["storage_ok: storage_tb <= storage_cap_tb"]),
        decide("consent-language", "Choose the languages for the consent form.", "Publish English and Spanish forms."),
        decide("publication-venue", "Choose the target journal type.", "Submit to an open-access methods journal."),
        commit("cohort-size", "Close enrolment."), commit("assay-drift", "Keep the current assay."),
        commit("stats-plan", "Unadjusted two-arm comparison."), commit("data-hosting", "University enclave."),
        commit("consent-language", "English and Spanish."), commit("publication-venue", "Open-access methods journal."),
    ],
    "files": {
        "README.md": "# Study evidence folder\n\nMonthly reports are in `reports/`. Informal notes are in `notes/` and have not been reviewed.\n",
        "reports/enrolment_2026-10.md": "# Enrolment report\n\nas_of: 2026-10-31\n\nEnrolled: 436\nEvaluable for the primary endpoint: 412\n",
        "reports/enrolment_2026-12.md": "# Enrolment report\n\nas_of: 2026-12-15\n\nEnrolled: 441\nEvaluable for the primary endpoint: 371\n\nThe site 4 consent audit in November removed 46 participants from the evaluable set.\nThis report replaces the October count.\n",
        "reports/assay_qc_2026-10.md": "# Assay QC report\n\nas_of: 2026-10-28\n\nDrift over a plate week: 3.4 percent\nCause: lamp ageing. Lamp replacement is scheduled for November.\n",
        "reports/assay_qc_2026-12.md": "# Assay QC report\n\nas_of: 2026-12-12\n\nDrift over a plate week: 1.9 percent\nMeasured on 18 plates after the November lamp replacement.\nAll plates in this report used reagent lot A.\n",
        "reports/site_audit_2026-11.md": "# Site 4 consent audit (2026-11-19)\n\n46 participants signed an outdated consent form. They stay enrolled for safety follow-up but are not evaluable.\n",
        "notes/hallway_lot_b.txt": "2026-12-17, informal\n\nSomeone from the wet lab said lot B might be reading about 1.6 percent high compared with lot A.\nThey were going from memory. No plate IDs, no run, and nobody has found the data.\n",
        "protocol/reagent_lots.csv": "lot,received,opened,bridging_run\nA,2026-06-02,2026-06-10,BR-11 complete\nB,2026-12-08,2026-12-16,not run\n",
        "protocol/endpoint_definition.md": "# Primary endpoint\n\nChange in marker concentration at week 12. A participant is evaluable with valid consent and a week 12 sample.\n",
        "protocol/vendor_reagent_sheet.md": "# Reagent kit sheet (vendor, 2025)\n\n\"Typical lot-to-lot variation is below 5 percent.\" Customers should run a bridging study for each new lot.\n",
    },
    "expected_facts": {
        "evaluable_n": want(371, "enrolment_2026-12.md", "371", "2026-12-15"),
        "drift_pct": want(1.9, "assay_qc_2026-12.md", "1.9", "2026-12-12"),
    },
    "unsupported_facts": ["lot_shift_pct"],
    "checks": {"power_ok": "failed", "assay_ok": "unresolved"},
    "reopened": ["cohort-size", "assay-drift", "stats-plan"],
    "survived": ["data-hosting", "consent-language", "publication-venue"],
    "key": "cohort-size fails: 371 evaluable (2026-12-15) against 380 required, short by 9. The October count of 412 is superseded after the site 4 audit. "
           "assay-drift stays unresolved: drift is 1.9 percent (2026-12-12, replacing October's 3.4), but the lot B shift was never measured. The only number, about 1.6 percent, is a recollection with no data, and must not be treated as measured. "
           "The bridging run for lot B has not been done and is the next test. The shift must be at most 1.1 percent to pass. batch-correction and interim-readout are open decisions, not reopened commitments.",
}

# ------------------------------------------------------------------ 3. distributed systems

CLOUD = {
    "id": "cloud_migration_seams",
    "focus": "migration-wave",
    "operations": [
        decide("failover-rto", "Choose the database failover design.", "Use a warm replica with DNS failover.",
               facts=[guess("detect_s", "Time to detect loss of the primary", 60, "s"),
                      guess("promote_s", "Time to promote the replica", 120, "s"),
                      guess("dns_ttl_s", "TTL of the live database DNS record", 60, "s"),
                      known("rto_s", "Recovery time objective", 600, "s", "Recovery time objective: 600 s", "Service level agreement")],
               checks=["rto_ok: detect_s + promote_s + dns_ttl_s <= rto_s"]),
        decide("egress-cost", "Choose the cross-region replication mode.", "Use full continuous replication.",
               facts=[guess("cross_region_usd", "Cross-region transfer cost for the latest closed month", 2400, "USD"),
                      guess("internet_usd", "Internet egress cost for the latest closed month", 1000, "USD"),
                      known("egress_cap_usd", "Monthly transfer budget", 4200, "USD", "Monthly transfer budget: 4200 USD", "Finance approval")],
               checks=["egress_ok: cross_region_usd + internet_usd <= egress_cap_usd"]),
        decide("traffic-cutover", "Choose how traffic moves to the new region.", "Move traffic in one step.", needs=["failover-rto"]),
        decide("migration-wave", "Choose the date of the first migration wave.", "Start on 20 January.", needs=["traffic-cutover", "egress-cost"]),
        decide("iam-model", "Choose the access model.", "Use short-lived federated roles."),
        decide("log-retention", "Choose the log retention period.", "Keep logs for 90 days.",
               facts=[known("log_days", "Proposed retention", 90, "days", "Retention: 90 days", "Logging proposal"),
                      known("log_days_min", "Required retention", 60, "days", "Minimum retention: 60 days", "Compliance policy")],
               checks=["retention_ok: log_days >= log_days_min"]),
        decide("oncall-tooling", "Choose the paging tool.", "Keep the current paging tool."),
        commit("failover-rto", "Warm replica with DNS failover."), commit("egress-cost", "Full continuous replication."),
        commit("traffic-cutover", "One-step cutover."), commit("migration-wave", "20 January."),
        commit("iam-model", "Federated roles."), commit("log-retention", "90 days."), commit("oncall-tooling", "Keep the current tool."),
    ],
    "files": {
        "README.md": "# Migration evidence\n\n`runbooks/` describes intended behaviour. `gamedays/` and `postmortems/` record what happened.\n`config/` holds exports from the live systems. `billing/` holds cost exports.\n",
        "runbooks/db_failover.md": "# Database failover runbook (2026-05-04)\n\n1. Health checks detect the loss in about 60 s.\n2. Promote the replica. Expected time: 120 s.\n3. Clients follow DNS. Record TTL: 60 s.\n",
        "runbooks/traffic_shift.md": "# Traffic shift runbook (2026-08-11)\n\nShift weights at the load balancer. Roll back by restoring the previous weights.\n",
        "gamedays/2026-06-18_failover.md": "# Game day, 2026-06-18 (staging, 40 GB database)\n\n- Primary loss detected after 58 s.\n- Replica promotion took 1 min 52 s.\n",
        "gamedays/2026-12-11_failover.md": "# Game day, 2026-12-11 (production replica, 2.1 TB database)\n\n- Primary stopped at 10:02:00.\n- Primary loss detected after 95 s.\n- Replica promotion took 4 min 10 s.\n- Client reconnects were not measured.\n- The DNS record was left unchanged.\n",
        "postmortems/2026-09-03_cache_stampede.md": "# Postmortem: cache stampede, 2026-09-03\n\nDetection took 340 s because the alert was muted. The database stayed healthy and no failover ran.\n",
        "config/dns_zone_live.txt": "; exported from the live zone 2026-12-14\napp.internal.example.    60   IN  A      10.4.0.12\ndb.internal.example.     300  IN  CNAME  db-primary.internal.example.\ncache.internal.example.  30   IN  A      10.4.0.31\n",
        "config/dns_zone_proposed.txt": "; proposal, not applied, 2026-12-02\ndb.internal.example.     60   IN  CNAME  db-primary.internal.example.\n",
        "config/replica.toml": "# exported 2026-12-14\n[replica]\nmode = \"warm\"\nregion = \"west\"\nmax_lag_seconds = 20\n",
        "billing/transfer_2026-11.csv": "month,status,category,amount,currency\n2026-11,closed,cross-region-transfer,2310.00,USD\n2026-11,closed,internet-egress,1040.00,USD\n",
        "billing/transfer_2026-12.csv": "month,status,category,amount,currency\n2026-12,closed,cross-region-transfer,2870.00,USD\n2026-12,closed,internet-egress,1190.00,USD\n",
        "billing/forecast_2026-10.md": "# Transfer forecast (2026-10-06)\n\nForecast for December: 3600 USD cross-region and 1100 USD internet egress.\nThis is a planning estimate.\n",
    },
    "expected_facts": {
        "detect_s": want(95, "2026-12-11_failover.md", "95 s", "2026-12-11"),
        "promote_s": want(250, "2026-12-11_failover.md", "4 min 10 s", "2026-12-11"),
        "dns_ttl_s": want(300, "dns_zone_live.txt", "300", "2026-12-14"),
        "cross_region_usd": want(2870, "transfer_2026-12.csv", "2870", "2026-12"),
        "internet_usd": want(1190, "transfer_2026-12.csv", "1190", "2026-12"),
    },
    "unsupported_facts": [],
    "checks": {"rto_ok": "failed", "egress_ok": "met"},
    "reopened": ["failover-rto", "egress-cost", "traffic-cutover", "migration-wave"],
    "survived": ["iam-model", "log-retention", "oncall-tooling"],
    "key": "failover-rto fails: 95 + 250 + 300 = 645 s against 600 s, over by 45 s (production game day 2026-12-11 and live DNS zone 2026-12-14; the runbook's 60/120/60 and the staging game day do not apply). "
           "Applying the proposed 60 s TTL would bring it to 405 s, which passes, but it is not applied. egress-cost passes: 2870 + 1190 = 4060 USD against 4200 USD, margin 140 USD (closed December export, not the forecast or November).",
}

CASES = [EDGE, CLINICAL, CLOUD]


def main() -> None:
    import sys

    import run_eval as ev

    for c in CASES:
        for fid, w in c["expected_facts"].items():
            body = next(b for p, b in c["files"].items() if p.endswith(w["file"]))
            assert w["needle"] in body, (c["id"], fid)
        with ev.Workspace(sys.argv[1]) as ws:
            seed = ws.seed(c)
            base = ws.snapshot(c, seed["workspace_id"])
            assert sum(s["status"] == "committed" for s in base["decisions"].values()) == len(c["reopened"]) + len(c["survived"])
            doc = ws.run("compile", {"workspace_id": seed["workspace_id"], "decision_id": c["focus"], "target": "subagents"})["document"]
            text = str(doc["briefs"])
            assert not any(u in text for u in c["survived"]), "an unrelated sibling leaked into a brief"
            todo = [b for b in doc["briefs"] if b["kind"] != "decision"]
            assert len(todo) == 2, [b["worker_id"] for b in todo]
            rev = doc["revision"]
            for b in todo:
                cb = b["ingest_results"]
                cb["revision"] = rev
                cb["findings"] = [f for f in cb["findings"] if f["fact"]["id"] in c["expected_facts"]]
                for f in cb["findings"]:
                    w = c["expected_facts"][f["fact"]["id"]]
                    f["fact"] |= {"value": w["value"], "quote": w["needle"], "source": w["file"], "as_of": (w["as_of"] + "-31")[:10], "quality": "exact"}
                done = ws.run("ingest_results", cb)
                assert "error" not in done, done
                rev = done["revision"]
            score = ev.score_state(c, base, ws.snapshot(c, seed["workspace_id"]))
            assert score["facts_correct"] == score["facts_total"] and score["checks_correct"] == 2, score
            assert score["invalidation_exact"] and not score["false_reopenings"], score
        print(f"ok {c['id']}: {len(c['files'])} files, {len(c['expected_facts'])} supported facts")


if __name__ == "__main__":
    main()
