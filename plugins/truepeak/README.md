# OGII True Peak

Put it last on the master, after the clipper or limiter. It finds the peaks that sit between samples and go over **Ceiling**, and cancels only those. Everything else passes through untouched, 264 samples late (reported to the host).

It gets within about a third of a dB of the ceiling. +3 dB is the default. Lower settings take the top off bright claps, because there the peaks are the clap's own edges. It is not a limiter: give it audio that is already at or under 0 dB.
