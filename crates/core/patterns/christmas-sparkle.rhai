// name: Christmas sparkle
// description: Classic red and green with golden sparkles that flash and fade.
// fps: 30
// duration: 20

fn setup() {
    this.glow = [];
    for i in 0..N {
        this.glow.push(0.0);
    }
}

fn frame(t, dt) {
    for i in 0..N {
        this.glow[i] *= 0.9;
    }
    for k in 0..3 {
        this.glow[random_int(0, N - 1)] = 1.0;
    }
}

fn pixel(led, t) {
    // Alternate colours in groups of ten along the string (integer division is intended).
    let base = if (led.i / 10) % 2 == 0 { rgb(190, 0, 0) } else { rgb(0, 140, 20) };
    mix(base * 0.7, GOLD, this.glow[led.i])
}
