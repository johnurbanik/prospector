"""Reference simulators for Track B. The answer keys come from here, never from a model."""

from __future__ import annotations

import json
from functools import lru_cache
from statistics import NormalDist
from typing import Any

import numpy as np

# ------------------------------------------------------------- correlated tail latency

TAIL: dict[str, Any] = {
    "stages": ["auth", "catalog", "pricing", "render"],
    "median_ms": [12.0, 18.0, 25.0, 9.0],
    "log_sigma": [0.35, 0.45, 0.55, 0.40],
    "log_correlation": [
        [1.00, 0.55, 0.45, 0.30],
        [0.55, 1.00, 0.65, 0.40],
        [0.45, 0.65, 1.00, 0.50],
        [0.30, 0.40, 0.50, 1.00],
    ],
    "arrival_rps": 600,
    "sla_ms": {"p99": 235, "p99.9": 320},
    "designs": {
        "A": {"pricing_workers": 36, "timeout_ms": None, "backoff_ms": 0, "usd_per_month": 8200},
        "B": {"pricing_workers": 36, "timeout_ms": 150, "backoff_ms": 10, "usd_per_month": 8900},
        "C": {"pricing_workers": 52, "timeout_ms": None, "backoff_ms": 0, "usd_per_month": 11600},
    },
}


@lru_cache(maxsize=4)
def _draws(independent: bool, n: int, seed: int) -> tuple[np.ndarray, np.ndarray]:
    med, sig = np.array(TAIL["median_ms"]), np.array(TAIL["log_sigma"])
    corr = np.eye(4) if independent else np.array(TAIL["log_correlation"])
    chol = np.linalg.cholesky(corr * np.outer(sig, sig))
    rng = np.random.default_rng(seed)
    x, y = (med * np.exp(rng.standard_normal((n, 4)) @ chol.T) for _ in range(2))
    return x, y


def tail(design: str, lam: float = 600, independent: bool = False, n: int = 1_500_000, seed: int = 11) -> dict[str, float]:
    d = TAIL["designs"][design]
    x, y = _draws(independent, n, seed)
    mean_s = TAIL["median_ms"][2] * np.exp(TAIL["log_sigma"][2] ** 2 / 2) / 1000
    f = 0.0
    for _ in range(100):
        rho = lam * (1 + f) * mean_s / d["pricing_workers"]
        if rho >= 1:
            return {"rho": rho, "retry": f, "p99": float("inf"), "p99.9": float("inf")}
        total = x[:, 0] + x[:, 1] + x[:, 2] / (1 - rho) + x[:, 3]
        g = float((total > d["timeout_ms"]).mean()) if d["timeout_ms"] else 0.0
        if abs(g - f) < 1e-5:
            break
        f = (f + g) / 2
    if d["timeout_ms"]:
        second = y[:, 0] + y[:, 1] + y[:, 2] / (1 - rho) + y[:, 3]
        total = np.where(total > d["timeout_ms"], d["timeout_ms"] + d["backoff_ms"] + second, total)
    p99, p999 = np.quantile(total, [0.99, 0.999])
    return {"rho": float(rho), "retry": f, "p99": float(p99), "p99.9": float(p999)}


def tail_ok(r: dict[str, float]) -> bool:
    return r["p99"] <= TAIL["sla_ms"]["p99"] and r["p99.9"] <= TAIL["sla_ms"]["p99.9"]


def tail_threshold(design: str) -> float:
    lo, hi = 300.0, 1400.0
    for _ in range(12):
        mid = (lo + hi) / 2
        lo, hi = (mid, hi) if tail_ok(tail(design, mid)) else (lo, mid)
    return (lo + hi) / 2


# --------------------------------------------------------------------- battery packs

BATTERY: dict[str, Any] = {
    "mission": {"power_w": 600, "discharge_hours_of_day": [12, 13, 14], "max_depth_of_discharge": 0.90},
    "ambient_c": "24 + 11*sin(2*pi*(d-105)/365) + 6*sin(2*pi*(h-9)/24)",
    "requirements": {"p05_life_days_min": 1825, "fault_margin_k_min": 45},
    "fade_multiplier_log_sigma": 0.15,
    "packs": {
        "P1": dict(V=51.2, C_ah=62, H=5, k=1.06, R0=0.040, Rth=1.1, Ea=52000, cal_per_day=7.0e-5, cyc_per_ah=1.3e-6, onset_c=130, usd=3100),
        "P2": dict(V=51.2, C_ah=70, H=5, k=1.05, R0=0.030, Rth=1.0, Ea=50000, cal_per_day=6.5e-5, cyc_per_ah=1.2e-6, onset_c=150, usd=3900),
        "P3": dict(V=48.1, C_ah=72, H=5, k=1.03, R0=0.018, Rth=0.9, Ea=58000, cal_per_day=5.0e-5, cyc_per_ah=0.9e-6, onset_c=100, usd=3500),
        "P4": dict(V=46.0, C_ah=80, H=5, k=1.04, R0=0.016, Rth=0.9, Ea=42000, cal_per_day=3.0e-5, cyc_per_ah=0.5e-6, onset_c=170, usd=5200),
    },
}
HORIZON = 4000
Z95 = NormalDist().inv_cdf(0.95)
P05_MULT = float(np.exp(BATTERY["fade_multiplier_log_sigma"] * Z95))  # life falls as the multiplier rises


def ambient(d: int, h: np.ndarray, offset: float = 0.0) -> np.ndarray:
    return 24 + offset + 11 * np.sin(2 * np.pi * (d - 105) / 365) + 6 * np.sin(2 * np.pi * (h - 9) / 24)


def life_days(pack: str, offsets: list[float], mults: list[float]) -> np.ndarray:
    """Life for paired (offset, multiplier) entries, vectorised; HORIZON means "at least"."""
    p = BATTERY["packs"][pack]
    off, mult = np.array(offsets)[None, :], np.array(mults)
    cur = BATTERY["mission"]["power_w"] / p["V"]
    h = np.arange(24)
    on = np.isin(h, BATTERY["mission"]["discharge_hours_of_day"])[:, None]
    fade, out = np.zeros(mult.size), np.full(mult.size, HORIZON)
    for d in range(HORIZON):
        cap = p["C_ah"] * (1 - fade)
        eff = cap * (cap / (cur * p["H"])) ** (p["k"] - 1)
        out[(eff * 0.90 < cur * 3) & (out == HORIZON)] = d
        if (out < HORIZON).all():
            break
        heat = p["Rth"] * cur**2 * p["R0"] * (1 + 1.5 * fade)
        kelvin = ambient(d, h)[:, None] + off + np.where(on, heat, 0) + 273.15
        arr = np.exp(-p["Ea"] / 8.314 * (1 / kelvin - 1 / 298.15))
        fade = np.minimum(fade + mult * (p["cal_per_day"] / 24 * arr.sum(0) + p["cyc_per_ah"] * cur * (arr * on).sum(0)), 0.95)
    return out


def fault_margin(pack: str) -> float:
    p = BATTERY["packs"][pack]
    hot = max(ambient(d, np.array([12, 13, 14])).max() for d in range(365))
    cur = BATTERY["mission"]["power_w"] / p["V"]
    return float(p["onset_c"] - (hot + p["Rth"] * (2.5 * cur) ** 2 * p["R0"] * 1.3))


def offset_threshold(pack: str) -> float:
    grid = [round(i * 0.05, 2) for i in range(81)]
    lives = life_days(pack, grid, [P05_MULT] * len(grid))
    return max(g for g, v in zip(grid, lives) if v >= BATTERY["requirements"]["p05_life_days_min"])


@lru_cache(maxsize=1)
def reference() -> dict[str, Any]:
    packs = {}
    for name in BATTERY["packs"]:
        nominal, p05 = life_days(name, [0, 0], [1, P05_MULT])
        packs[name] = {"nominal_days": int(nominal), "p05_days": int(p05), "margin_k": round(fault_margin(name), 1)}
    return {
        "tail": {d: tail(d) for d in "ABC"},
        "tail_independent": {d: tail(d, independent=True) for d in "ABC"},
        "tail_threshold_rps": {d: round(tail_threshold(d)) for d in "AC"},
        "packs": packs,
        "p2_offset_threshold_c": offset_threshold("P2"),
    }


if __name__ == "__main__":
    print(json.dumps(reference(), indent=1))
