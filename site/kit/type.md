## roles

Everything is Geist Mono. Text takes a [`TypeRole`], which sets its size, weight and line height at the text size the person chose. The app's own words are lowercase, and what comes from a person keeps its case.

## space

Gaps and padding are steps of one scale, which grows with the text size. A [`Stack`] takes a step, and `Look::space` gives one in points.
