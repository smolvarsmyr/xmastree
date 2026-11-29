// name: Twinkle
// description: Warm white lights that twinkle softly like candles.
// fps: 30
// duration: 20

fn setup() {
    // Give every LED its own phase and speed.
    this.phase = [];
    this.speed = [];
    for i in 0..N {
        this.phase.push(random());
        this.speed.push(random(0.2, 0.9));
    }
}

fn pixel(led, t) {
    let p = this.phase[led.i] + t * this.speed[led.i];
    let b = 0.08 + 0.92 * wave(p) ** 4;
    WARM_WHITE * b
}
