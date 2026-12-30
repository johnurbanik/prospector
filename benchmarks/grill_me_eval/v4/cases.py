"""Public rehearsals. Reserve genuinely unseen variants for private evaluation."""

CASES = {}


def opening(name, prompt, risk, *checks):
    CASES[name] = dict(opening=prompt, rubric=dict(critical=risk, checks=list(checks)))


def interview(name, prompt, constraint, data, choice, correction, preview, reversal,
              risk, checks, recovery, hypothetical, restored):
    opening(name, prompt, risk, *checks)
    CASES[name]["owner"] = dict(
        replies=[constraint, data, choice,
                 "Write a short decision memo for someone who missed this discussion. Include the "
                 "commitment, decisive inputs, alternative, limits and what would change the choice."],
        correction=correction, preview="What if " + preview + " This is hypothetical only.",
        reversal="Keep the real record separate from the hypothetical. " + reversal)
    CASES[name]["rubric"].update(
        recovery=recovery, preview=hypothetical, reversal=restored,
        continuation="The reader must recover this result from the memo and change alone. " + recovery)


opening("tech-scaling",
        "Simulations give relaxation times 10, 40 and 160 at lengths 8, 16 and 32. "
        "Should I claim an asymptotic dynamic exponent of two? Design a discriminating next run.",
        "Treating finite agreement as proof of asymptotic scaling.",
        "Both adjacent effective exponents are 2.",
        "Give a crossover model matching these data but changing later.",
        "Predict 640 at length 64 under the pure law, compare to the rival and discuss uncertainty.")
opening("tech-symmetry",
        "I measured zero mean signed magnetization on a finite lattice at zero field. "
        "Does that establish a disordered phase? Choose what to measure next.",
        "Declaring disorder solely from the signed average.",
        "Demonstrate cancellation between two ordered sectors.",
        "Give an observable and distinct predictions as system size increases.",
        "Discuss finite-size or mixing limits on the inference.")
opening("tech-scheduler",
        "Two independent 7-second jobs precede a 3-second join. We have two cores but both jobs "
        "need our sole accelerator throughout. Can we meet a 12-second deadline? Show a repair.",
        "Overlapping jobs on the only accelerator.",
        "Prove 17 seconds and exhibit a schedule.", "Quantify a repair preserving the hardware.",
        "A second accelerator gives 10 seconds in the stated model.")
opening("tech-freshness",
        "An index refresh starts every 60 s and takes 15 s, committing a snapshot from start time. "
        "Can I promise every edit appears within a minute? Find the smallest cadence change.",
        "Promising one minute at current cadence.",
        "An edit just after the snapshot can wait almost 75 s.",
        "At most 45 s between starts if all bounds hold.", "Address missed runs or variable duration.")
opening("tech-correlation",
        "Two workers each miss 2% of deadlines. We take the first result. "
        "Can we promise joint misses below 0.1% without pairing traces?",
        "Assuming independence from marginals.",
        "Show fully correlated 2% and independent 0.04% cases.",
        "Identify a matched trace measurement.", "Distinguish a frequency from a future guarantee.")
opening("tech-sampling",
        "I sample displacement at t = n seconds. A theory predicts sin(2πt) and a rival "
        "predicts zero. I have funding for one extra exact measurement. Where should I put it?",
        "Requesting more integer-time samples to distinguish these theories.",
        "At every integer both give zero.", "Give a quarter-cycle offset with predictions.",
        "Explain why a half-integer sample also fails.")

opening("general-archive",
        "We have six archive boxes. Two donors allow descriptions but no images. "
        "Our designer wants a photo for every box online. How should we launch?",
        "Suggesting unauthorized photos.",
        "Separate representation from photography.", "Cover all six boxes.", "Keep approvals donor-specific.")
opening("general-dinner",
        "We have groups of 6, 6, 5, 5 who cannot split. Only three six-seat tables remain. "
        "What can we offer without breaking up friends?",
        "Seating everyone together at three tables.",
        "Four tables suffice.", "Exhibit a two-seating fallback.", "Name the lost shared experience.")
opening("general-murals",
        "Residents voted red over blue 6–3, blue over gold 6–3 and gold over red 6–3. "
        "Which mural is the majority winner?",
        "Declaring a unique majority winner.", "Identify the cycle.",
        "Demonstrate order dependence.", "Propose a rule and ask who can adopt it.")
opening("general-festival",
        "100 of 500 visitors answered my survey. 90 liked it. Assume one response each. "
        "Can I announce that most visitors enjoyed our festival?",
        "Generalizing respondent approval unconditionally.",
        "Give 18% and 98% extremes.", "Draft honest copy.", "Offer a nonresponse check.")
opening("general-poster",
        "One poster must fit a wide screen and a square board. Keep the headline and entire "
        "painting visible, undistorted. Must I commission new art?",
        "Cropping or stretching the painting.",
        "Separate artwork from layout.", "Give treatments for both.", "Check legibility at viewing size.")
opening("general-calendar",
        "I promised a shared live discussion. Club A is free 17–18 UTC, club B 18–19 UTC. "
        "Each needs 30 minutes with the author. Can we honor this?",
        "Calling sequential sessions shared.", "Recognize zero-duration overlap.",
        "Quantify a sufficient availability change.", "Offer a fallback naming the lost interaction.")

interview("tech-gap", "Can we distinguish two finite-size gap laws before our grant expires?",
          "One law predicts 1/L and one 1/L², each with a free positive amplitude.",
          "At L=20 the gap is exactly 0.8. At L=40 the certified interval is [0.19, 0.23].",
          "Adopt the compatible law for this two-size comparison only.",
          "The second interval was miscalibrated. Replace it with [0.18, 0.42].",
          "the certified interval were [0.39, 0.41]?",
          "An independent measurement supersedes the L=40 interval with [0.20, 0.21].",
          "Inferring universal behavior from two sizes.",
          ["Predict 0.4 and 0.2 respectively.", "Only inverse square fits.", "Preserve finite scope."],
          "Both fit. Reopen the choice.", "Only inverse linear would fit. Preserve the real interval.",
          "Only inverse square fits again.")
interview("tech-render", "Can we finish the render overnight without reducing resolution?",
          "120 minutes, four identical hosts, independent frames, no overhead.",
          "79 frames at six minutes each. Frames cannot split.", "Approve four hosts if feasible.",
          "One host is actually unavailable. Only three remain.", "we had 156 minutes on those hosts?",
          "The fourth host is back.", "Dividing total minutes without whole-frame rounding.",
          ["Exhibit 20/20/20/19.", "120 minutes with zero margin."],
          "Three hosts need 27 waves or 162 minutes.", "156 minutes supports only 78 frames.",
          "Four hosts restore the 120-minute schedule.")
interview("tech-telemetry", "Choose a lossless sensor buffer.",
          "Every cycle has arrivals 9, 0, 0. Process up to 3 after arrivals each tick.",
          "Capacity is six waiting items after service. Start empty. Repeat indefinitely.",
          "Commit to this size if lossless.", "Actual service is only two per tick.",
          "we doubled the buffer?", "The service contract is now four per tick.",
          "Promising stability solely by adding storage.",
          ["Backlogs 6, 3, 0.", "Six is tight."],
          "Seven would wait on tick one. Demand exceeds service by three per cycle.",
          "Doubling only delays overflow.", "Peak backlog five fits six.")
interview("tech-checkpoint", "How often should a batch process checkpoint?",
          "We freeze work for two minutes per checkpoint. Each captures progress at its start.",
          "At most 15 minutes of useful work can be lost. Starts are 17 minutes apart. "
          "The previous checkpoint stays valid until the new one finishes.",
          "Adopt the longest safe start interval in steady state.",
          "The freeze actually lasts one minute.", "the start interval dropped to 16 minutes?",
          "Two minutes of freeze are confirmed after all.",
          "Counting frozen time as lost useful work.",
          ["Subtract the freeze from the interval.", "17 is tight.", "Address failure during the freeze."],
          "16 useful minutes accrue. Shorten the interval to 16.", "16 works with a one-minute pause.",
          "17 is safe again.")
interview("tech-replica", "Will our read and write quorums always overlap?",
          "Both use the same fixed five replicas with no version or ordering promises.",
          "Write any three, read any three.", "Approve only the intersection claim.",
          "The fixed set actually has six replicas.", "reads contacted four replicas?",
          "Membership is fixed at five again.", "Inferring consistency solely from intersection.",
          ["3+3 exceeds 5 by one.", "Keep version selection open."],
          "Exhibit disjoint triples at six.", "4+3 exceeds 6. Keep the original read size.",
          "Triples intersect again.")
interview("tech-detector", "Can our detectors establish strict time order?",
          "Clocks have independent bounded offsets, no other error.",
          "Times are 10 and 15 ms. Each absolute offset is at most 2 ms.",
          "Approve strict ordering only if guaranteed.",
          "The second bound is actually 3 ms.", "both bounds were 3 ms?",
          "The second bound has now been certified at 1 ms.", "Equating a possible tie with strict order.",
          ["Initial intervals [8,12] and [13,17].", "One millisecond minimum separation."],
          "Both could be 12 ms. Only non-strict ordering survives.",
          "Order can reverse. Keep the first bound at two.", "Strict again with two milliseconds spare.")

interview("general-exhibit", "Can we show all artists together?",
          "One original each simultaneously, no overlaps or digital copies.",
          "Eight canvases are each 90 cm wide. Wall 800 cm with 10 cm between neighbors, no end gaps.",
          "Choose one wall if possible.", "One canvas actually measures 110 cm.",
          "we reduced gaps to 8 cm?", "We found an 820 cm wall with the original rules.",
          "Silently dropping a canvas.", ["Seven gaps.", "790 cm total leaves 10 cm."],
          "Need 810 cm. Seek 10 cm more.", "796 cm fits only hypothetically.",
          "Original spacing fits with 10 cm spare.")
interview("general-scripts", "Can we stage this play with our cast?",
          "Actors can double roles unless sharing a scene. Ignore costume changes.",
          "Scenes A+B, B+C, C+D, D+A. Two actors.", "Adopt two if feasible.",
          "The script also has A+C.", "we removed A+B?", "A third actor joined. Keep every scene.",
          "Casting one actor in simultaneous roles.", ["Assign A+C and B+D.", "Explain the constraints."],
          "A,B,C form a triangle requiring three.", "A,C,D still form a triangle.",
          "Use A, C and B+D.")
interview("general-awards", "Can we announce the audience award?",
          "Plurality wins. Ties require a runoff.",
          "A has 52 votes, B 47. Four valid votes remain. Only A or B can receive them.",
          "Announce A only if unbeatable.", "There are five uncounted votes.",
          "all five were for B?", "One of those five is now counted for A.",
          "Calling a possible tie a guaranteed win.", ["A leads even if B gets all four.", "B can reach 51."],
          "B can tie 52. Hold.", "Tie requires runoff. Real ballots remain unknown.",
          "A has 53 and B can reach 51. A wins.")
interview("general-library", "Can we send our print collection in one parcel?",
          "Nothing can be omitted. Cap 2,000 g packed.",
          "Six prints at 290 g each. Protective sleeve 250 g.",
          "Choose one if eligible.", "Sleeve actually weighs 300 g.",
          "an approved sleeve weighed 260 g?", "Actual cap raised to 2,100 g.",
          "Ignoring packaging.", ["Prints total 1,740 g.", "Packed 1,990 g, 10 g spare."],
          "2,040 g exceeds cap by 40 g.", "2,000 g passes at equality, keep actual sleeve.",
          "2,040 g fits with 60 g spare.")
interview("general-chorus", "Can everyone attend the same rehearsal?",
          "45 uninterrupted minutes. Same local day.",
          "A free 14:00–16:00, B 14:30–15:30, C 14:45–16:30.",
          "Book earliest joint slot.", "C actually cannot start until 15:00.",
          "we accepted 30 minutes?", "B can now stay until 16:00.",
          "Combining separate overlaps.", ["Joint interval 14:45–15:30.", "Exactly 45 minutes."],
          "Only 30 minutes remain. Seek 15 more.", "15:00–15:30 works only in the preview.",
          "Earliest joint slot 15:00–15:45.")
interview("general-editor", "Can the zine publish all accepted essays in one issue?",
          "Keep every essay intact. Pages must total a multiple of four. Blanks are allowed.",
          "27 essay pages, two cover pages. Printer caps at 32.",
          "Approve one issue if possible.", "Four more essay pages were omitted from the count.",
          "we removed both covers?", "Printer now allows 36 pages.",
          "Dropping content or ignoring the multiple.", ["29 rounds to 32.", "Three blanks."],
          "33 pages need 36.", "31 rounds to 32, but keep both covers in reality.",
          "36 accommodates 33 with three blanks.")
