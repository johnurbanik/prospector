"""Offline reference solutions for synthetic decision problems with different mechanics."""
import itertools as it
import json
from collections import Counter
from fractions import Fraction


def phase():
    q = "Schedule periodic camera traffic on one bus. What is the smallest buffer that guarantees zero loss, and which offsets do we ship?"
    def solve(jitter):
        candidates = []
        for b,c in it.product(range(6),range(8)):
            peaks = []
            for drift in ([0,1] if jitter else [0]):
                arrivals = [7*(t%4==0)+9*(t%6==b)+11*(t%8==(c+drift)%8) for t in range(24)]
                assert sum(arrivals)<24*5
                qlen=peak=0
                for v in arrivals*2:
                    peak=max(peak,qlen+v)
                    qlen=max(0,qlen+v-5)
                peaks.append(peak)
            candidates.append((max(peaks),b,c))
        return min(candidates)
    a,b=solve(False),solve(True)
    r = ("Ticks start at zero, queue initially empty. A injects 7 frames every 4 ticks with offset 0. "
         "B injects 9 every 6 ticks at offset b in 0..5. C injects 11 every 8 ticks at offset c in 0..7. "
         "Measure occupancy after all arrivals before service of up to 5 frames each tick. Run forever. "
         "Tie-break by smallest b then smallest c.")
    u = "C may actually run at c or (c+1) mod 8, fixed forever but unknown. Select robust offsets. Give peak for both realizations and prove minimality."
    def peak(b,c):
        return max(sum(7*(t%4==0)+9*(t%6==b)+11*(t%8==c) for t in range(k,k+n))-5*(n-1)
                   for k in range(24) for n in range(1,25))
    return ["phase",q,r,u,f"1 Nominal (peak,b,c)={a}. 2 Period 24 and stable 111<120, justify finite peak check. "
            f"3 Revised (peak,b,c)={b}. 4 Actual peaks {peak(*b[1:])},{peak(b[1],(b[2]+1)%8)}. "
            "5 Correct minimality method over offsets and both drifts with periodic backlog."]


def spectroscopy():
    q="Decide whether we can publish a unique excitation ladder. Which scan should we repeat to settle the assignment most cheaply?"
    def plans(tol):
        # E(n) = g*n + h*n^2 + baseline.
        return [(g,h,z) for g,h,z in it.product(range(7,18),range(1,6),range(-4,5))
                if all(abs(g*n+h*n*n+z-y)<=tol for n,y in [(1,15),(3,61),(5,132)])]
    def scan(s):
        return min((max(Counter(g*n+h*n*n+z for g,h,z in s).values()),n) for n in [2,4,6,7,8])
    a,b=plans(2),plans(3)
    r=("Exact integer energies E(n)=g*n+h*n^2+z. g integer 7..17, h integer 1..5, constant integer baseline z=-4..4. "
       "Measurements (1,15),(3,61),(5,132) have separate hard errors up to 2. "
       "One extra exact E(n) at n in 2,4,6,7,8. Minimize worst remaining triples, then n.")
    u="All old tolerances widen to 3. Re-optimize, count the survivors and give an example of the worst residual ambiguity or unique decoding."
    k=scan(b)[1]
    bins=Counter(g*k+h*k*k+z for g,h,z in b)
    return ["spectrum",q,r,u,f"1 Initial {len(a)} compatible triples, unique iff one. 2 Initial (worst remaining,n)={scan(a)}. "
            f"3 Revised count {len(b)}. 4 Revised (worst remaining,n)={scan(b)}. 5 Worst outputs {[e for e,v in bins.items() if v==max(bins.values())]}, give example or decoding."]


def nodes():
    q="Choose a minimal set of maintenance depots so any single outage still leaves each district covered. Defend it against the cheaper alternatives."
    sites=dict(A='1235',B='2467',C='1378',D='458',E='1268',F='3456',G='2578',H='1467',I='2356',J='3478')
    costs=dict(zip(sites,[9,6,7,4,8,6,7,9,5,8]))
    def solve(paired):
        plans=[]
        for n in range(1,11):
            for p in it.combinations(sites,n):
                if all(sum(d in sites[s] for s in p)>=2 for d in '12345678') and (
                    not paired or all(any(d in sites[s] for s in p if s not in fault)
                                      for fault in ['BF','CG','EH'] for d in '12345678')):
                    plans.append((sum(costs[s] for s in p),''.join(p)))
        return sorted(plans)
    a,b=solve(False),solve(True)
    r=("Districts 1..8. Each depot serves the listed digits. Choose any subset. Minimize summed cost then alphabetic ID string. "
       +" ".join(f"{s}={d} cost {costs[s]}." for s,d in sites.items()))
    u="The same design must now also survive either B+F down, C+G down, or E+H down. Re-optimize and give best distinct fallback and its cost. Show why the old plan changes or holds."
    return ["depots",q,r,u,f"1 Nominal best {a[0]}. 2 Double coverage necessity and sufficiency plus optimality argument. 3 Revised best {b[0]}. 4 Revised runner-up {b[1]}. 5 Explicitly test initial against pairs and preserve single failures."]


def queue():
    q="We can sequence six workflows on a shared compressor then an uplink. Choose the best permutation and justify the schedule."
    jobs=[(3,8),(6,2),(5,6),(7,4),(2,5),(5,3)]
    def rank(outage):
        result=[]
        for order in it.permutations(range(6)):
            a=b=0
            for j in order:
                t,w=jobs[j]
                a+=t
                s=max(a,b)
                if outage and s<19 and s+w>13:
                    s=19
                b=s+w
            result.append((b,''.join('ABCDEF'[j] for j in order)))
        return sorted(result)
    a,b=rank(False), rank(True)
    r=("Each job needs compression then upload, one machine per stage, simultaneous stages allowed. Both stages use the same order, all released at 0, no preemption. "
       "Durations (compression,upload) A(3,8) B(6,2) C(5,6) D(7,4) E(2,5) F(5,3). Minimize finish time then alphabetical order.")
    u="The uplink will be offline on [13,19). Recompute, give legal upload slots, and say how many distinct permutations attain that same finish time."
    return ["flow",q,r,u,f"1 Nominal (finish,order)={a[0]}. 2 Valid recurrence or lower bound with witness. 3 Revised {b[0]}. 4 Valid upload slots including outage. 5 Count {sum(v[0]==b[0][0] for v in b)} tied optima."]


def missing():
    q="Do we certify the model across both domains or delay? I need worst cases consistent with every reported aggregate."
    r=("Two domains A and B each contain 100 records. Each has 50 positives and 50 negatives. Pooled true positives=84, pooled false positives=18. "
       "Domain A has exactly 54 predicted positives. Require sensitivity >=78% and specificity >=76% in BOTH domains for every feasible allocation. All counts integer.")
    u="A reviewer establishes that A false positives are between 10 and 13 inclusive. Re-evaluate and give the weakest extra restriction on that count which guarantees the decision."
    # A fp=x, tp=54-x; B fp=18-x, tp=30+x. need x<=15,x>=9,x<=12,x>=6.
    return ["audit",q,r,u,"1 Parametrize A FP x and A TP 54-x, B FP 18-x, B TP 30+x. 2 Feasible x=4..18 and no certificate. 3 Revised x=10..13 fails. 4 x=13 gives A specificity 74%. 5 Need x<=12 for revised range, overall passing 9..12."]


def screens():
    q="Set our acceptance number for a small batch inspection. Minimize the sample size, then choose the smallest passing threshold. Can the lab meet our budget?"
    r=("Batch of 36 units. Draw n without replacement uniformly. Accept when at most c drawn units are defective. "
       "At 2 defects in batch acceptance must be at least 95%; at 9 defects at most 5%. Budget n<=20.")
    from math import comb
    def prob(n,k,c):
        return sum(Fraction(comb(k,i)*comb(36-k,n-i),comb(36,n)) for i in range(c+1))
    def plan(bad):
        return next((n,c,float(prob(n,2,c)),float(prob(n,bad,c))) for n in range(1,37) for c in range(n+1)
                    if prob(n,2,c)>=Fraction(95,100) and prob(n,bad,c)<=Fraction(5,100))
    a,b=plan(9),plan(7)
    u="Now protect against 7 defects instead of 9. Recompute minimum and threshold even if over budget. Give acceptance probabilities and show why one fewer draw fails."
    return ["inspection",q,r,u,f"1 Hypergeometric without replacement. 2 Nominal (n,c,good,bad)={a} with budget decision. 3 Revised (n,c)={b[:2]} with budget. 4 Revised acceptance {b[2:]} within .001. 5 One fewer at c={b[1]} accepts bad with probability {float(prob(b[0]-1,7,b[1]))}, lower c violates good or equivalent full enumeration."]


def market():
    q="Which forecasting engine should we deploy under distribution shift? Optimize worst-case expected loss, not average rank."
    r=("Loss in states X,Y,Z,W: A=(8,2,12,4) B=(5,9,3,10) C=(7,6,6,7). "
       "State shares are nonnegative multiples of .05 summing to 1. X+Y between .35 and .65 inclusive, W<=.25. "
       "Use one engine. Give each engine's worst loss and a worst mix for the winner.")
    u="We can now mix exactly two engines 50:50, taking mean loss state by state, or keep a single. Which is minimax? Give all pair bounds and a worst mix. If tied prefer single, then alphabetic."
    rows=[(8,2,12,4),(5,9,3,10),(7,6,6,7)]
    mixes=[(x,y,20-x-y-w,w) for x,y,w in it.product(range(14),range(14),range(6)) if 7<=x+y<=13]
    def worst(i,j):
        return max((sum(p*(a+b) for p,a,b in zip(m,rows[i],rows[j]))/40,m) for m in mixes)
    a=[worst(i,i) for i in range(3)]
    b=[worst(i,j) for i,j in it.combinations(range(3),2)]
    return ["shift",q,r,u,f"1 Single bounds in ABC order with example maximizers in twentieths {a}. 2 Minimax choice and valid witness. 3 Pair bounds AB AC BC {b}. 4 Revised choice with valid witness. 5 Explain averaging before maximizing. Other exact maximizers valid."]


def testplan():
    q="We need an economical calibration panel distinguishing all six optical states even when a sensor returns an erasure. Which sensors do we install?"
    rows=["0010110101","1010101011","0101001110","0110111000","1001010011","1111000100"]
    costs=[3,6,2,4,4,5,3,7,4,2]
    def opt(d):
        plans=[(sum(costs[k] for k in p),''.join('ABCDEFGHIJ'[k] for k in p))
               for size in range(11) for p in it.combinations(range(10),size)
               if all(sum(a[k]!=b[k] for k in p)>=d for a,b in it.combinations(rows,2))]
        return sorted(plans)[:2]
    r=("Six possible physical states give the following ten binary sensor readings in ABCDEFGHIJ order: "+' '.join(rows)+
       ". Sensor costs 3 6 2 4 4 5 3 7 4 2. Pick any subset minimizing cost then alphabetic. Any one selected reading may be missing, position known.")
    u="Two readings may now be missing. Is there a solution? Give minimum panel, cost and best distinct fallback if available, or exact conflicting pair."
    return ["panel",q,r,u,f"1 At least two distinct readings per pair initially. 2 Nominal optimum {opt(2)} (first item). 3 Need three per pair for two erasures. 4 Revised optimum and cost from {opt(3)}. 5 Fallback from same list or show impossibility."]


def cases():
    return [f() for f in [phase,spectroscopy,nodes,queue,missing,screens,market,testplan]]


if __name__ == "__main__":
    print(json.dumps(cases(),indent=2))
