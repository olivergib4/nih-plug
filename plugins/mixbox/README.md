# Mix Box

One bar of the mix drawn as a box, so you can see who fills which part of it and where things collide.

- Time runs left to right (one bar, locked to the host's tempo), frequency bottom to top.
- Blue is drums, orange is growl, green is sub, violet is any other bus. The stronger the colour, the louder.
- A **red frame** marks a spot where the growl or the sub is within the margin of the drums while the drums sound.
- An **amber frame** marks a spot in the run-up to a drum (about 150 ms) where the growl is still within the second margin of the drum that follows.
- The lines under the box count both kinds and give the closest case in dB.

## Setup

Put one copy last on the drums, one on the growls and one on the sub, and set "This is" on each. Any copy shows the whole box. The copies only listen; the sound passes through untouched.

To see where loudness is lost, put one more copy last on the master and set it to "Master (last on the master)". Cells that leave the master 2 dB or more quieter than the buses sent them in get a white corner, and a line under the box gives the overall loss and the row that gives up the most. Buses without a copy are not counted, so cover everything that is loud (use "Other" for extra buses).

For a reference, put a fourth copy on a reference track, set it to Reference, play the reference alone for a few bars and switch "Hold reference" on. Its box stays, and is saved with the project.

"Show" switches every box between the whole signal, the centre only and the sides only.

## 1.0.1

- **Timing.** A host gives every plugin the same song position, but each track hears the song late by
  whatever sits before the copy, and by a different amount per track. 1.0.0 drew every bus where it heard
  it, so the drums and the growl were shifted against each other and the collision marks were wrong. Now
  the Master copy is used to line the buses up (the delays that make the buses add up to the master), and
  "Line up with the beat" moves the picture so the hardest drum hit sits on a beat line. Without a Master
  copy nothing can be lined up, and the Timing line says so.
- **Rows.** The row filters are 24 dB per octave instead of 12, so a growl at 150 Hz no longer shows up
  in the Sub row.
- **Lost level.** A new role, "Growl + sub bus" (last on that bus), splits the lost level into what the
  bus takes and what the master takes. Row figures are now the row's own totals. A copy hears its track
  before the track's fader, so a fader pulled down after a copy counts as lost level too.

## 1.0.2

- The picture is anchored by the kick (the hardest drum hit below 120 Hz) on beat 1 instead of by the
  nearest eighth note: the chain in distructo is about 390 ms late, more than an eighth, and 1.0.1 drew
  the hits on beats 2 and 4. "Move the picture (half beats)" is there for a pattern whose kick is elsewhere.

## 1.0.3

- The picture and the collision marks now judge every bus as it is after a ceiling at full scale (the
  master clip), not as it leaves its bus: a clap that leaves the drums bus 24 dB over full scale does not
  arrive that loud, so the old numbers made the drums look far further ahead than they are. Switch
  "After the master ceiling" off to see the buses as they leave. Lost level is still counted on the buses
  as they leave.

## 1.1.0: carving

Set "Carve" to Growls or Sub, then click or drag in the box: every click takes "Cut per click" (3 dB) more
out of that bus in that cell, down to 24 dB; shift-click or right-click puts a cell back. The copy on that
bus makes the cut, with minimum-phase bells (no pre-ringing, no latency), at that point of every bar, and
measures after its own cut, so the box shows the bus as it now is. The cuts are saved with the project by
the copy on the carved bus. They repeat every bar: automate "Clear growl cuts" or the device's on switch
for sections that should not have them. The timing of the cuts comes from the Master copy lining the
buses up, so keep one on the master.

## 1.2.0: the stack, a rule, and cuts that follow the song

- **Stack view** ("Draw": Stack against the ceiling, the default). Every spot is a container whose top is
  full scale. It is filled as far as the master lets the mix through, split by who sent how much (blue
  drums, green sub, orange growl, violet other); what the master throws away sits on top in red. Point
  at a spot and the line under the box reads every bus there and what the master does with it.
- **A rule: give way to the sidechain.** Feed the growls to the sidechain of the copy on the sub and set
  "Give way to the sidechain by". While the growls (250 Hz to 8 kHz) are within 12 dB of their loudest the
  sub steps back, fully at their loudest; where they rest the sub is back in full. No latency. On
  distructo, up to 4 dB: growl mids heard +0.8 dB, growl top end through the master 77% -> 84%, for a sub
  1.4 dB down between hits (a sub turned down all the time needs about 3 dB for the same).
- **Cuts follow the song.** "Cuts repeat every" 1, 2, 4 or 8 bars, counted from the start of the song. The
  box shows and paints the bar the song is in (also while stopped), so the fourth and eighth bar of a
  drop can be cut differently. "Cuts on (this copy)" on the growls' or the sub's copy can be automated,
  so the cuts only work where the arrangement says so.
- Ctrl-click sets a whole row (a bus out of one range for the whole bar), Alt-click a whole column (out
  of one moment in every range).
- With cuts longer than one bar the box shows the bar just played instead of an average of the last few.

## 1.3.0: what a move is worth

- Every bus copy keeps how its waveform is spread over level in each column of the bar. Folded together
  these say how much of the time the mix is at the master's ceiling, and what that share would be with a
  bus a dB up or down. On distructo's stems the share matches the real clip to within a point per column,
  and the growl gains come out 0.07 to 0.09 dB under the real ones.
- New lines under the box: how much of the time the mix is at the ceiling between the drum hits (measured
  by the Master copy, and as worked out from the buses: if they disagree, something reaches the master
  without a copy on it); what 1 dB more growl, 1 dB less sub and 1 dB more sub do to the growl that is
  heard; how far the growl is under the drum that follows.
- A strip along the top of the box shows which bus holds the mix against the ceiling in each column.
  Red in a spot says something is lost there; the strip says what to move to get it back.

## 1.3.1

- What a move is worth is worked out on the buses as they reach the master: a copy hears its bus before the
  track's fader and the growl + sub bus, so the growls (-3 dB group fader on distructo) and the sub went
  into the sum too hot, and 1.3.0 said the mix was at the ceiling 28% of the time against a measured 19%.
  The Bus copy now supplies both level changes.

## 1.4.0: the gap to the reference

- "Draw" set to Gap: every spot shows how far the finished mix is over (green) or under (red) the reference,
  each at its own level, full colour at 9 dB. A line gives the whole mix against the reference and the
  rows furthest under and over; pointing at a spot reads its gap.
- The reference is laid over the mix by its hits, so a reference whose drop sits a little off the grid
  (Creator: 62 ms early) still lines up. Switch "Kick on beat 1" off to leave both where they are.
- The window is wider, so the long lines are no longer cut off.

## 1.4.1

- The lines under the box fit the window (the longest were cut off at the right).
- The gap to the reference is only shown against a held reference; one that is still listening gave
  nonsense (+13 dB in the template, where nothing was held).
- "Hold the box": no copy updates the picture, so the readings of the drop stay when the song runs on
  into the next section.
- The rule line no longer says "off" while the song is stopped.
- Regular-weight, darker text.
