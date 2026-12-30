"""Independent reference calculations for the two hardest component fixtures."""
from fractions import Fraction as F
from itertools import product


def replica_cost():
    # missing[i] is the machine without stream i. Half-unit arithmetic is exact.
    rates = [9, 7, 4]
    capacities = [16, 13, 11]
    prices = [3, 1, 2]
    machines = range(3)
    witnesses = []
    for missing in product(machines, repeat=3):
        ingest = [sum(r for r, absent in zip(rates, missing) if absent != m)
                  for m in machines]
        assignments = [list(product(*[
            [i for i in machines if i not in (failed, absent)] for absent in missing
        ])) for failed in machines]
        for readers in product(*assignments):
            extra = [max(sum(r for r, reader in zip(rates, plan) if reader == m)
                         for plan in readers) for m in machines]
            upgrade = [max(0, 2 * (load - cap) + x)
                       for load, cap, x in zip(ingest, capacities, extra)]
            cost = sum(x * p for x, p in zip(upgrade, prices))
            witnesses.append((cost / 2, missing, readers, [x / 2 for x in upgrade]))
    assert len(witnesses) == 216
    result = min(witnesses)
    assert result[0] == 19
    return result


def scaling_design():
    # Fit the two susceptibility models from both original measurements.
    a = F(72, 12**2)
    b = (F(288, 24) - F(72, 12)) / (24**2 - 12**2)
    c = F(72, 12) - b * 12**2
    def predictions(n):
        return a*n**2, b*n**3+c*n
    assert predictions(12) == (72, 72) and predictions(24) == (288, 288)
    admissible = []
    for n, cost in [(30, 60), (36, 100), (48, 160)]:
        for calibrated in (False, True):
            gain_error = F(1, 50 if calibrated else 5)
            bound = 4 + (30 if n == 30 else 0)
            windows = [(y * (1 - gain_error) - bound, y * (1 + gain_error) + bound)
                       for y in predictions(n)]
            total = cost + 50 * calibrated
            if total <= 170 and windows[0][1] < windows[1][0]:
                admissible.append((total, n, calibrated, windows))
    assert len(admissible) == 1 and admissible[0][:3] == (150, 36, True)
    return admissible[0]


if __name__ == "__main__":
    print("Replicas", replica_cost())
    print("Scaling", scaling_design())
