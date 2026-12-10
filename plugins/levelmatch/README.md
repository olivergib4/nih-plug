# Level Match

Sets one track to a fixed level with one press, so the Focus knob after it always starts from the same balance, whatever the patch.

## Use

1. Put one copy **last** on the growl group and one **last** on the sub track.
2. Set **This is** on each copy (Growls, Sub).
3. Play the drop for a few seconds, then press **Match** on each.

The window shows one line: how far the track is over or under its target. Match works out a fixed trim that puts it on the target. The trim then stays put until Match is pressed again; nothing rides the level while the song plays. **Trim back to 0 dB** removes it.

## What is read

The level before the trim, in the band the Focus trade is made in: 400 Hz to 2.5 kHz for the growls, below 150 Hz for the sub. It is the average of the 50 ms frames of the last seven seconds that are within 10 dB of the loudest one, so the gaps around the kick and the clap do not pull it down. While nothing plays the reading holds.
