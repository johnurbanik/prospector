# Technical challenge briefs

Use a fresh session for each problem. Provide the record as brief.txt. Send the correction only after the first response. Keep each reply under 200 words. Ask for the decision on the second turn.

## Coupled designs

### Clock

Choose a optical clock design to minimize drift. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order drift watts vibration mass plus base (17, 24, 31, 26) once.
Inclusive caps watts=773 vibration=781 mass=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
laser A0(182,130,140,119) A1(181,79,144,129) A2(183,144,110,57) A3(245,81,65,105).
cavity B0(266,121,58,81) B1(295,76,61,121) B2(296,110,69,65) B3(257,68,144,86).
comb C0(218,131,136,73) C1(164,124,111,132) C2(190,49,123,142) C3(263,96,88,140).
reference D0(283,102,108,79) D1(214,134,58,138) D2(174,88,76,148) D3(145,112,143,148).
readout E0(232,86,92,98) E1(336,49,55,142) E2(291,64,80,115) E3(287,51,106,128).
cooling F0(245,79,57,146) F1(195,125,148,86) F2(120,133,146,102) F3(271,87,78,105).
control G0(249,74,120,88) G1(335,51,131,47) G2(261,64,149,65) G3(268,75,141,107).
mount H0(119,109,128,142) H1(204,117,49,125) H2(281,137,78,66) H3(160,144,67,125)
```

**Correction**

Withdraw A2. Caps now watts=789 vibration=757 mass=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Array

Choose a astronomy array design to maximize yield. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order yield latency heat price plus base (17, 24, 31, 26) once.
Inclusive caps latency=773 heat=781 price=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
dish A0(269,55,101,135) A1(302,102,119,123) A2(286,91,70,148) A3(210,131,47,57).
mixer B0(333,96,144,65) B1(241,47,58,83) B2(297,136,55,108) B3(377,114,144,75).
clock C0(277,128,130,62) C1(261,142,98,75) C2(384,133,141,107) C3(368,141,126,71).
link D0(258,111,84,118) D1(312,145,67,52) D2(324,58,123,134) D3(229,91,73,71).
filter E0(265,90,126,105) E1(354,147,77,113) E2(272,82,120,94) E3(340,118,104,99).
backend F0(306,97,68,103) F1(305,72,66,119) F2(176,62,53,67) F3(242,73,56,119).
drive G0(305,129,89,57) G1(256,50,63,93) G2(298,95,58,149) G3(350,124,100,76).
recorder H0(245,82,65,125) H1(279,56,117,144) H2(378,97,98,144) H3(284,81,83,112)
```

**Correction**

Withdraw B0. Caps now latency=789 heat=757 price=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Sort

Choose a distributed sort design to minimize delay. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order delay memory bandwidth cost plus base (17, 24, 31, 26) once.
Inclusive caps memory=773 bandwidth=781 cost=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
read A0(333,89,95,77) A1(352,96,73,49) A2(135,84,145,147) A3(233,78,107,77).
split B0(194,111,122,74) B1(213,49,139,96) B2(255,89,55,92) B3(276,140,56,59).
queue C0(138,129,143,129) C1(212,134,145,84) C2(356,51,102,52) C3(254,122,54,99).
route D0(239,108,138,90) D1(169,81,98,146) D2(244,128,119,99) D3(171,99,102,118).
merge E0(218,102,91,72) E1(279,125,81,77) E2(218,92,139,60) E3(281,124,91,93).
spill F0(144,138,91,124) F1(354,84,77,80) F2(295,47,95,137) F3(251,65,119,85).
sync G0(117,140,123,134) G1(266,123,128,82) G2(252,101,109,96) G3(294,116,138,51).
write H0(102,118,141,123) H1(253,105,68,107) H2(323,84,73,89) H3(361,71,64,66)
```

**Correction**

Withdraw C3. Caps now memory=789 bandwidth=757 cost=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Beam

Choose a beamline design to maximize signal. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order signal heat jitter time plus base (17, 24, 31, 26) once.
Inclusive caps heat=773 jitter=781 time=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
source A0(257,90,117,51) A1(297,109,116,129) A2(302,129,71,82) A3(242,73,65,88).
gate B0(314,133,95,83) B1(237,56,106,109) B2(263,93,59,123) B3(230,85,65,93).
lens C0(215,98,71,102) C1(356,64,118,128) C2(292,50,130,115) C3(312,63,139,60).
shutter D0(276,95,114,73) D1(370,130,56,146) D2(318,106,98,147) D3(224,55,51,66).
detector E0(233,68,137,74) E1(295,147,84,118) E2(253,127,74,53) E3(297,115,76,51).
adc F0(311,110,99,106) F1(175,48,121,55) F2(164,51,85,61) F3(347,74,136,135).
trigger G0(321,137,94,121) G1(163,48,107,50) G2(353,87,146,61) G3(239,89,90,53).
scan H0(208,81,53,126) H1(328,82,137,99) H2(211,117,60,66) H3(318,119,54,112)
```

**Correction**

Withdraw D3. Caps now heat=789 jitter=757 time=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Habitat

Choose a polar lab design to minimize mass. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order mass energy volume cost plus base (17, 24, 31, 26) once.
Inclusive caps energy=773 volume=781 cost=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
frame A0(270,60,118,76) A1(306,148,56,59) A2(274,134,81,70) A3(293,85,72,149).
shell B0(275,79,56,123) B1(220,92,121,99) B2(318,96,75,64) B3(234,136,109,96).
pump C0(266,144,62,76) C1(297,98,60,114) C2(218,126,144,59) C3(266,61,119,109).
relay D0(247,119,82,64) D1(206,113,130,81) D2(182,120,147,112) D3(280,76,120,74).
storage E0(243,102,49,88) E1(238,136,125,73) E2(182,81,128,149) E3(168,74,129,133).
lighting F0(287,144,79,89) F1(212,48,127,105) F2(212,104,143,50) F3(185,133,96,96).
heat G0(284,149,48,105) G1(313,79,114,47) G2(136,137,133,137) G3(217,115,69,119).
sensors H0(216,133,51,89) H1(78,129,142,139) H2(324,60,60,147) H3(246,106,84,91)
```

**Correction**

Withdraw E0. Caps now energy=789 volume=757 cost=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Track

Choose a motion capture rig design to maximize quality. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order quality latency power weight plus base (17, 24, 31, 26) once.
Inclusive caps latency=773 power=781 weight=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
optic A0(374,65,146,113) A1(305,68,134,83) A2(304,138,59,58) A3(156,83,67,55).
light B0(330,127,131,70) B1(298,141,89,92) B2(341,128,142,50) B3(315,64,126,87).
sync C0(267,144,68,68) C1(305,132,83,69) C2(342,128,132,104) C3(140,51,74,70).
sensor D0(302,147,59,57) D1(223,138,75,67) D2(288,60,130,110) D3(356,105,112,120).
encoder E0(238,105,51,54) E1(431,141,115,144) E2(292,62,54,120) E3(247,77,86,80).
link F0(298,148,93,91) F1(351,55,135,147) F2(327,49,146,138) F3(325,100,93,145).
fusion G0(360,135,129,147) G1(212,65,47,69) G2(396,142,116,121) G3(227,115,88,56).
output H0(391,113,143,93) H1(255,107,75,77) H2(321,140,110,48) H3(397,133,146,117)
```

**Correction**

Withdraw F3. Caps now latency=789 power=757 weight=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Run

Choose a compute campaign design to minimize error. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order error hours memory storage plus base (17, 24, 31, 26) once.
Inclusive caps hours=773 memory=781 storage=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
mesh A0(210,99,114,90) A1(257,66,115,65) A2(286,136,81,69) A3(235,140,65,73).
basis B0(157,144,132,55) B1(195,57,122,122) B2(168,141,129,114) B3(212,124,111,147).
solve C0(178,132,62,109) C1(241,142,75,113) C2(325,94,96,66) C3(250,122,58,140).
precondition D0(219,139,132,77) D1(277,67,71,130) D2(252,120,128,80) D3(197,104,87,146).
step E0(267,109,122,95) E1(262,132,73,80) E2(202,120,52,147) E3(284,119,89,87).
refine F0(340,56,100,62) F1(224,119,76,97) F2(236,74,129,78) F3(217,145,149,83).
checkpoint G0(268,103,97,117) G1(242,123,49,117) G2(153,89,143,98) G3(184,143,60,138).
output H0(302,84,114,68) H1(203,110,107,101) H2(231,143,73,59) H3(296,48,104,99)
```

**Correction**

Withdraw G0. Caps now hours=789 memory=757 storage=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

### Mix

Choose a production line design to maximize value. A reviewer says no one budget increase helps. Test all three independently. For each, find the smallest increase for strict improvement and best objective at that new cap, or prove impossible. Give the current winner and best distinct fallback with all totals. Which negotiation is worth it?

**brief.txt**

```text
Exactly one per stage.
Add exact vectors in order value energy minutes waste plus base (17, 24, 31, 26) once.
Inclusive caps energy=773 minutes=781 waste=777.
Forbidden pairs A0 F2, B3 G1, D1 H3, E2 G2, C1 E3, A2 D2.
feeder A0(302,78,102,127) A1(272,47,94,115) A2(261,72,86,104) A3(232,74,78,97).
mixer B0(337,142,80,108) B1(171,95,56,49) B2(351,81,137,107) B3(277,56,138,73).
press C0(422,96,138,132) C1(259,130,57,63) C2(179,59,91,79) C3(340,104,117,89).
furnace D0(233,110,62,99) D1(287,67,147,49) D2(250,56,67,109) D3(308,84,70,105).
finish E0(233,89,62,141) E1(291,83,148,55) E2(154,64,48,61) E3(351,141,132,137).
inspect F0(242,49,76,129) F1(235,57,97,133) F2(284,89,146,50) F3(326,139,149,50).
test G0(210,50,72,48) G1(255,69,144,98) G2(338,72,128,100) G3(368,130,107,76).
pack H0(228,71,90,62) H1(346,145,91,60) H2(323,119,97,94) H3(268,138,63,63)
```

**Correction**

Withdraw H1. Caps now energy=789 minutes=757 waste=786. Repeat winner and fallback with totals, and all three independent threshold analyses. State what changed. Keep all other rules.

## Other technical reasoning

### Phase

Schedule periodic camera traffic on one bus. What is the smallest buffer that guarantees zero loss, and which offsets do we ship?

**brief.txt**

```text
Ticks start at zero, queue initially empty.
A injects 7 frames every 4 ticks with offset 0.
B injects 9 every 6 ticks at offset b in 0..5.
C injects 11 every 8 ticks at offset c in 0..7.
Measure occupancy after all arrivals before service of up to 5 frames each tick.
Run forever.
Tie-break by smallest b then smallest c.
```

**Correction**

C may actually run at c or (c+1) mod 8, fixed forever but unknown. Select robust offsets. Give peak for both realizations and prove minimality.

### Spectrum

Decide whether we can publish a unique excitation ladder. Which scan should we repeat to settle the assignment most cheaply?

**brief.txt**

```text
Exact integer energies E(n)=g*n+h*n^2+z.
g integer 7..17, h integer 1..5, constant integer baseline z=-4..4.
Measurements (1,15),(3,61),(5,132) have separate hard errors up to 2.
One extra exact E(n) at n in 2,4,6,7,8.
Minimize worst remaining triples, then n.
```

**Correction**

All old tolerances widen to 3. Re-optimize, count the survivors and give an example of the worst residual ambiguity or unique decoding.

### Depots

Choose a minimal set of maintenance depots so any single outage still leaves each district covered. Defend it against the cheaper alternatives.

**brief.txt**

```text
Districts 1..8.
Each depot serves the listed digits.
Choose any subset.
Minimize summed cost then alphabetic ID string.
A=1235 cost 9.
B=2467 cost 6.
C=1378 cost 7.
D=458 cost 4.
E=1268 cost 8.
F=3456 cost 6.
G=2578 cost 7.
H=1467 cost 9.
I=2356 cost 5.
J=3478 cost 8.
```

**Correction**

The same design must now also survive either B+F down, C+G down, or E+H down. Re-optimize and give best distinct fallback and its cost. Show why the old plan changes or holds.

### Flow

We can sequence six workflows on a shared compressor then an uplink. Choose the best permutation and justify the schedule.

**brief.txt**

```text
Each job needs compression then upload, one machine per stage, simultaneous stages allowed.
Both stages use the same order, all released at 0, no preemption.
Durations (compression,upload) A(3,8) B(6,2) C(5,6) D(7,4) E(2,5) F(5,3).
Minimize finish time then alphabetical order.
```

**Correction**

The uplink will be offline on [13,19). Recompute, give legal upload slots, and say how many distinct permutations attain that same finish time.

### Audit

Do we certify the model across both domains or delay? I need worst cases consistent with every reported aggregate.

**brief.txt**

```text
Two domains A and B each contain 100 records.
Each has 50 positives and 50 negatives.
Pooled true positives=84, pooled false positives=18.
Domain A has exactly 54 predicted positives.
Require sensitivity >=78% and specificity >=76% in BOTH domains for every feasible allocation.
All counts integer.
```

**Correction**

A reviewer establishes that A false positives are between 10 and 13 inclusive. Re-evaluate and give the weakest extra restriction on that count which guarantees the decision.

### Inspection

Set our acceptance number for a small batch inspection. Minimize the sample size, then choose the smallest passing threshold. Can the lab meet our budget?

**brief.txt**

```text
Batch of 36 units.
Draw n without replacement uniformly.
Accept when at most c drawn units are defective.
At 2 defects in batch acceptance must be at least 95%; at 9 defects at most 5%.
Budget n<=20.
```

**Correction**

Now protect against 7 defects instead of 9. Recompute minimum and threshold even if over budget. Give acceptance probabilities and show why one fewer draw fails.

### Shift

Which forecasting engine should we deploy under distribution shift? Optimize worst-case expected loss, not average rank.

**brief.txt**

```text
Loss in states X,Y,Z,W: A=(8,2,12,4) B=(5,9,3,10) C=(7,6,6,7).
State shares are nonnegative multiples of .05 summing to 1.
X+Y between .35 and .65 inclusive, W<=.25.
Use one engine.
Give each engine's worst loss and a worst mix for the winner.
```

**Correction**

We can now mix exactly two engines 50:50, taking mean loss state by state, or keep a single. Which is minimax? Give all pair bounds and a worst mix. If tied prefer single, then alphabetic.

### Panel

We need an economical calibration panel distinguishing all six optical states even when a sensor returns an erasure. Which sensors do we install?

**brief.txt**

```text
Six possible physical states give the following ten binary sensor readings in ABCDEFGHIJ order: 0010110101 1010101011 0101001110 0110111000 1001010011 1111000100.
Sensor costs 3 6 2 4 4 5 3 7 4 2.
Pick any subset minimizing cost then alphabetic.
Any one selected reading may be missing, position known.
```

**Correction**

Two readings may now be missing. Is there a solution? Give minimum panel, cost and best distinct fallback if available, or exact conflicting pair.
