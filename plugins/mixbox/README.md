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
