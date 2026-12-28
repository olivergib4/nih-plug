# Growl Front

Brings the start of each growl forward. Put it on the growl bus and set its sidechain to the clap, which tells it where the beats are.

- **Width**: fills the sides from the centre. The mono sum loses about 1 dB in the growl's body.
- **Attack**: brings the bright start (2.5 to 8 kHz) up to the level of the growl's own body. Where a growl has no bright start, it borrows the bright part of the same beat of an earlier bar.
- **Lift**: turns the first 210 ms of the note up, back to normal by 320 ms.
- **Beat 1, 2, 4**: which beats it works on, for a clap on beat 3. The clap beat is left alone, apart from Width from 200 ms after the clap.

No latency. A clap is recognised by its sound, so a kick on the same bus is ignored. Where no clap has played for a while (an intro, a break, the first beats of a drop) it counts from the playhead, for a clap on beat 3. It has to hear one clap in the set first to do that; this is saved with the set. In the first bar there is no earlier growl to borrow from, so Attack does less there.
