# Max Width

Put it last on the growl group. When the sides get louder than **Max width** compared to the centre, it turns the sides down until they fit. It never widens, never touches the centre (so mono is unchanged) and adds no latency.

It measures above 150 Hz, over about 30 ms. It aims for the limit and gets there smoothly, so a sudden change can pass it for a moment. A sound with almost no centre is not muted: it aims for at most 9 dB of side cut, or 4.5 dB of the sound's own level. Such a sound still disappears in mono, and the window says so. Off fades any cut away within 5 ms, then passes the samples straight through.
